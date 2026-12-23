import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ChangePlanReceipts } from "../../shared/features/change-plans-ui/ChangePlanReceipts";
import {
  appendAgentReturnToPath,
  agentReturnDescriptorFromManagementSearch,
} from "../../shared/features/agent-navigation";
import type {
  ChangeJobSnapshot,
  ChangePlan,
  ChangePlanErrorCode,
} from "../../shared/features/change-plans";
import { experimentalSubscriptionsQueryOptions } from "../../shared/features/experimental-subscriptions";
import { usePersistentVisibility } from "../../shared/ui/PersistentSurface";
import { isChangeSnapshotId } from "../../shared/features/change-snapshots";
import { notifyUndoableChange } from "../../shared/features/change-snapshots-ui/undoToastStore";
import type { FeaturePorts } from "../../shared/features/ports";
import { useFeatures } from "../../shared/features/provider";
import {
  featureKeys,
  markFirstUseGuideCompleted,
  useWorkBuddyModelIds,
  useWorkBuddyStatus,
} from "../../shared/features/queries";
import type { ModelWriteTarget } from "../../shared/features/types";
import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import {
  InlineNotice,
  Input,
  SecretInput,
  Spinner,
} from "../../shared/ui/primitives";
import { CatalogDetail } from "../../shared/ui/catalog";
import {
  FieldFeedback,
  focusControl,
  isErrorNotice,
  ModelsSection,
  useFieldNotices,
  useSaveReceiptFocus,
  type Notice,
} from "./feedback";
import { isHttpUrl, parseManualModelIds } from "./quickSetup";
import { GroupedModelChips, ModelSearchField } from "./modelChips";
import { InlineModelProbeButton } from "../../shared/features/controls/InlineModelProbeButton";
import { ModelConnectivityTest } from "./ModelConnectivityTest";
import {
  ModelsPanelHeader,
  ModelsExistingSection,
  NoApiKeyOption,
  useModelsDraftCommit,
} from "./modelsShared";
import { WorkBuddySubscriptionSection } from "./WorkBuddySubscriptionSection";
import { WorkBuddySavePlanWorkspace, hasUnconfirmedAuthority } from "./apply";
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
import {
  addUniqueModelIds,
  filterModelIds,
  splitWorkBuddyDraft,
} from "./workBuddyModels";
import type { BlockedWriteRecord } from "./writeReceipts";
import {
  confirmReviewedTarget,
  reconcileTargetAuthority,
  type TargetReconciliationResult,
} from "./writeReconcile";

type WorkBuddySaveRequest = Parameters<
  FeaturePorts["workbuddy"]["saveModels"]
>[0];

const EMPTY_MODEL_IDS: readonly string[] = [];

type WorkBuddyNoticeField =
  | "baseUrl"
  | "apiKey"
  | "fetch"
  | "draft"
  | "save"
  | "existing";

export function WorkBuddyPanel({
  active,
  writesBlocked = false,
  blockedRecord,
  onBlockWrites,
  onRecoverWrites,
  onPlanWriting,
}: {
  active: boolean;
  writesBlocked?: boolean;
  blockedRecord?: BlockedWriteRecord;
  onBlockWrites?: (record?: Omit<BlockedWriteRecord, "target">) => void;
  onRecoverWrites?: () => void;
  onPlanWriting?: (pending: boolean) => void;
}) {
  const { ports } = useFeatures();
  const navigate = useNavigate();
  const { search } = useLocation();
  const queryClient = useQueryClient();
  const statusQuery = useWorkBuddyStatus(active);
  const modelIdsQuery = useWorkBuddyModelIds(active);
  const surfaceVisible = usePersistentVisibility();
  const policy = useQuery(
    experimentalSubscriptionsQueryOptions(
      ports.experimentalSubscriptions,
      active && surfaceVisible,
    ),
  );
  const showSubscription = policy.isSuccess && policy.data.visible;
  const [selectedMode, setSourceMode] = useState<"api" | "subscription">("api");
  const sourceMode = showSubscription ? selectedMode : "api";
  const sourceModeRef = useRef(sourceMode);
  useEffect(() => {
    sourceModeRef.current = sourceMode;
  }, [sourceMode]);
  const [saveCredentialError, setSaveCredentialError] =
    useState<CredentialChangePlanErrorCode | null>(null);
  const [saveFeedbackFocusTick, setSaveFeedbackFocusTick] = useState(0);
  const saveButtonRef = useRef<HTMLButtonElement>(null);
  const { receiptButtonRef, rememberSave, focusSavedReceipt } =
    useSaveReceiptFocus();
  const saveFeedbackRef = useRef<HTMLDivElement>(null);
  const submittedSourceModeRef = useRef<"api" | "subscription">("api");
  const [subscriptionWriting, setSubscriptionWriting] = useState(false);
  const [localWritesBlocked, setLocalWritesBlocked] = useState(false);
  const localWritesBlockedRef = useRef(false);
  const [planWriting, setPlanWriting] = useState(false);
  const writesPaused = writesBlocked || localWritesBlocked;
  // A later recheck must not revive a plan started before the block.
  const writeGeneration = useRef(0);
  useLayoutEffect(() => {
    if (writesPaused) writeGeneration.current += 1;
  }, [writesPaused]);
  const [baseUrl, setBaseUrl] = useState("");
  const [apiKey, setApiKeyState] = useState("");
  const apiKeyRef = useRef("");
  const [allowNoApiKey, setAllowNoApiKey] = useState(false);
  const [manualDraft, setManualDraft] = useState("");
  const [draftModelIds, setDraftModelIds] = useState<string[]>([]);
  const [fetchedSourceIds, setFetchedSourceIds] = useState<Set<string>>(
    () => new Set(),
  );
  const [existingSearch, setExistingSearch] = useState("");
  const [draftSearch, setDraftSearch] = useState("");
  const [existingOpen, setExistingOpen] = useState(false);
  const [truncated, setTruncated] = useState(false);
  const [busy, setBusy] = useState<
    "fetch" | "save" | "delete" | "reachability" | null
  >(null);
  const { notices, show, clear, dismiss } =
    useFieldNotices<WorkBuddyNoticeField>();
  const [pendingDeleteId, setPendingDeleteId] = useState<string | null>(null);
  const deleteOriginRef = useRef<HTMLElement | null>(null);
  const [workBuddyWriteTargets, setWorkBuddyWriteTargets] = useState<
    readonly ModelWriteTarget[]
  >([]);
  const [workBuddySaveRequest, setWorkBuddySaveRequest] =
    useState<WorkBuddySaveRequest | null>(null);
  const workBuddySaveRequestRef = useRef<WorkBuddySaveRequest | null>(null);
  useLayoutEffect(() => {
    workBuddySaveRequestRef.current = workBuddySaveRequest;
  }, [workBuddySaveRequest]);
  const [workBuddySavePlan, setWorkBuddySavePlan] = useState<ChangePlan | null>(
    null,
  );
  const [workBuddySavePreviewError, setWorkBuddySavePreviewError] = useState<{
    code: ChangePlanErrorCode;
    message?: string;
  } | null>(null);
  const [recheckFeedback, setRecheckFeedback] =
    useState<TargetReconciliationResult | null>(null);
  const recheckLockRef = useRef(false);
  const currentBlock = useRef({ record: blockedRecord });
  useLayoutEffect(() => {
    const previous = currentBlock.current.record;
    if (previous === blockedRecord) return;
    currentBlock.current = { record: blockedRecord };
    setPendingDeleteId(null);
    setRecheckFeedback(null);
    if (previous) {
      dismiss("existing");
      dismiss("save");
    }
  }, [blockedRecord, dismiss]);
  const writeLock = useRef(false);
  const notifiedUndoSnapshotsRef = useRef<Set<string>>(new Set());
  const submittedRevisionRef = useRef(0);
  const mountedRef = useRef(true);
  const baseUrlInputRef = useRef<HTMLInputElement>(null);
  const apiKeyInputRef = useRef<HTMLInputElement>(null);
  const manualModelsInputRef = useRef<HTMLInputElement>(null);
  const draftCommit = useModelsDraftCommit();

  // If the owning page lifts a propagated write block after recheck, release
  // the local shadow guard too so recovery in PresetBatchDrawer works.
  const prevWritesBlockedRef = useRef(writesBlocked);
  useEffect(() => {
    if (prevWritesBlockedRef.current && !writesBlocked) {
      localWritesBlockedRef.current = false;
      setLocalWritesBlocked(false);
      if (busy === null && !subscriptionWriting) {
        writeLock.current = false;
      }
    }
    prevWritesBlockedRef.current = writesBlocked;
  }, [writesBlocked, busy, subscriptionWriting]);

  const notifyWorkBuddyUndoOnce = (
    snapshotId: string | null | undefined,
    summary: string,
  ) => {
    if (
      !isChangeSnapshotId(snapshotId) ||
      notifiedUndoSnapshotsRef.current.has(snapshotId)
    ) {
      return;
    }
    notifiedUndoSnapshotsRef.current.add(snapshotId);
    notifyUndoableChange({
      snapshotId,
      summary,
      apps: ["workbuddy"],
    });
  };

  const reportPlanWriting = (pending: boolean) => {
    onPlanWriting?.(pending);
    if (mountedRef.current) setPlanWriting(pending);
  };

  const blockUnconfirmed = () => {
    onBlockWrites?.({
      outcome: "unknown",
      ...(statusQuery.data?.revision
        ? { beforeRevision: statusQuery.data.revision }
        : {}),
      ...(statusQuery.data?.path ? { paths: [statusQuery.data.path] } : {}),
    });
    if (!mountedRef.current) return;
    writeLock.current = true;
    localWritesBlockedRef.current = true;
    // Keep a local guard as well: dismissing the workspace must never reopen
    // writes while the page-level block is still propagating or absent.
    setLocalWritesBlocked(true);
  };

  const handleRecheckBlocked = async (review?: TargetReconciliationResult) => {
    if (
      recheckLockRef.current ||
      busy !== null ||
      planWriting ||
      subscriptionWriting ||
      Boolean(
        workBuddySaveRequest || workBuddySavePlan || workBuddySavePreviewError,
      )
    )
      return;
    if (review && !blockedRecord) return;
    recheckLockRef.current = true;
    const session = currentBlock.current;
    const isCurrent = () =>
      mountedRef.current && currentBlock.current === session;
    setBusy("fetch");
    setRecheckFeedback(null);
    try {
      const result =
        review && blockedRecord
          ? await confirmReviewedTarget(
              ports,
              queryClient,
              "workbuddy",
              blockedRecord,
              review,
              isCurrent,
            )
          : await reconcileTargetAuthority(
              ports,
              queryClient,
              "workbuddy",
              blockedRecord,
              isCurrent,
            );
      if (!isCurrent()) return;
      if (result.ok) {
        localWritesBlockedRef.current = false;
        setLocalWritesBlocked(false);
        writeLock.current = false;
        onRecoverWrites?.();
        dismiss("save");
      } else {
        setRecheckFeedback(result);
      }
    } finally {
      recheckLockRef.current = false;
      if (mountedRef.current) setBusy(null);
    }
  };

  const markDraftChanged = () => {
    draftCommit.markDirty();
    if (
      workBuddySaveRequest &&
      workBuddySavePlan?.status !== "consumed" &&
      !writeLock.current
    ) {
      handleWorkBuddySaveDismiss();
    }
  };

  const setApiKey = (value: string) => {
    apiKeyRef.current = value;
    setApiKeyState(value);
    setSaveCredentialError(null);
    markDraftChanged();
  };
  const clearApiKey = () => {
    apiKeyRef.current = "";
    if (mountedRef.current) setApiKeyState("");
  };

  const openAuthPage = () => {
    const descriptor = agentReturnDescriptorFromManagementSearch(search);
    navigate(
      descriptor ? appendAgentReturnToPath("/auth", descriptor) : "/auth",
    );
  };

  const handleCredentialAction = (kind: CredentialErrorActionKind) => {
    if (workBuddySavePlan || workBuddySaveRequest) {
      handleWorkBuddySaveDismiss();
    }
    switch (kind) {
      case "open_auth":
      case "retry_credential":
        openAuthPage();
        break;
      case "focus_configuration":
        focusControl(baseUrlInputRef.current);
        break;
      case "focus_api_key":
        focusControl(apiKeyInputRef.current);
        break;
      case "recheck_credential":
        startSave();
        break;
    }
  };

  const presentCredentialError = (code: CredentialChangePlanErrorCode) => {
    setSaveCredentialError(code);
    dismiss("save");
    if (code === "missing_api_key") {
      show("apiKey", {
        tone: "error",
        title: "尚未填写 API Key，请补充后再保存。",
      });
      focusControl(apiKeyInputRef.current);
      return;
    }
    setSaveFeedbackFocusTick((tick) => tick + 1);
  };

  useEffect(() => {
    if (saveFeedbackFocusTick === 0 || saveCredentialError === null) return;
    focusControl(saveFeedbackRef.current);
  }, [saveFeedbackFocusTick, saveCredentialError]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      apiKeyRef.current = "";
    };
  }, []);

  const refreshAuthoritativeState = async (): Promise<boolean> => {
    try {
      const [statusResult, modelIdsResult] = await Promise.all([
        statusQuery.refetch(),
        modelIdsQuery.refetch(),
      ]);
      if (
        statusResult.isError ||
        statusResult.data === undefined ||
        modelIdsResult.isError ||
        modelIdsResult.data === undefined
      ) {
        return false;
      }
      return statusResult.data.revision === modelIdsResult.data.revision;
    } catch {
      return false;
    }
  };

  const validateConnection = (): boolean => {
    if (!isHttpUrl(baseUrl.trim())) {
      show("baseUrl", {
        tone: "error",
        title: "请输入有效的服务地址",
        description:
          "只带 /v1 的 https 接口地址（例如 https://api.deepseek.com/v1）",
      });
      focusControl(baseUrlInputRef.current);
      return false;
    }
    if (!allowNoApiKey && !apiKeyRef.current.trim()) {
      show("apiKey", { tone: "error", title: "请输入 API Key" });
      focusControl(apiKeyInputRef.current);
      return false;
    }
    const credential = apiKeyRef.current.trim();
    if (credential) {
      const parsed = new URL(baseUrl.trim());
      const collision =
        parsed.hostname.includes(credential.toLocaleLowerCase("en-US")) ||
        parsed.pathname.split("/").some((segment) => {
          if (segment.includes(credential)) return true;
          try {
            return decodeURIComponent(segment).includes(credential);
          } catch {
            return false;
          }
        });
      if (collision) {
        show("baseUrl", {
          tone: "error",
          title: "服务地址不能包含 API Key",
        });
        focusControl(baseUrlInputRef.current);
        return false;
      }
    }
    return true;
  };

  const fetchModels = async () => {
    if (writeLock.current || !validateConnection()) return;
    if (workBuddySaveRequest && workBuddySavePlan?.status !== "consumed")
      handleWorkBuddySaveDismiss();
    const submittedApiKey = apiKeyRef.current.trim();
    writeLock.current = true;
    setBusy("fetch");
    clear();
    try {
      const result = await ports.workbuddy.fetchModels({
        baseUrl: baseUrl.trim(),
        apiKey: submittedApiKey,
        allowNoApiKey,
      });
      if (!mountedRef.current) return;
      if (
        submittedApiKey &&
        result.models.some((modelId) =>
          modelId.trim().includes(submittedApiKey),
        )
      ) {
        throw new Error("credential-model-id-conflict");
      }
      setDraftModelIds((current) => addUniqueModelIds(current, result.models));
      markDraftChanged();
      setFetchedSourceIds(new Set(result.models));
      setTruncated(result.truncated);
      show("fetch", {
        tone: result.truncated ? "warning" : "info",
        title: result.truncated
          ? "已达到可显示的模型数量上限"
          : `已读取 ${result.models.length} 个模型`,
        description: "请确认选择后再保存。",
      });
    } catch {
      if (mountedRef.current)
        show("fetch", {
          tone: "error",
          title: "模型读取失败",
          description: "请检查地址、凭据和服务状态后重试。",
        });
    } finally {
      if (mountedRef.current) setBusy(null);
      writeLock.current = false;
    }
  };

  const collectDraftIds = (): string[] =>
    addUniqueModelIds(draftModelIds, parseManualModelIds(manualDraft));

  const fillManualModels = () => {
    const pending = parseManualModelIds(manualDraft);
    if (pending.length === 0) {
      show("draft", { tone: "error", title: "请输入模型 ID" });
      focusControl(manualModelsInputRef.current);
      return;
    }
    const submittedApiKey = apiKeyRef.current.trim();
    if (
      submittedApiKey &&
      pending.some((modelId) => modelId.includes(submittedApiKey))
    ) {
      show("draft", {
        tone: "error",
        title: "模型 ID 不能包含 API Key",
        description: "请检查模型 ID 后重试。",
      });
      focusControl(manualModelsInputRef.current);
      return;
    }
    setDraftModelIds((current) => addUniqueModelIds(current, pending));
    setManualDraft("");
    markDraftChanged();
    dismiss("draft");
  };

  const clearDraftModels = () => {
    setDraftModelIds([]);
    setFetchedSourceIds(new Set());
    setTruncated(false);
    markDraftChanged();
  };

  const buildSaveRequest = (draftIds: string[]): WorkBuddySaveRequest => {
    const { selectedModelIds, manualModelIds } = splitWorkBuddyDraft(
      draftIds,
      fetchedSourceIds,
    );
    const request = {
      baseUrl: baseUrl.trim(),
      apiKey: apiKeyRef.current.trim(),
      allowNoApiKey,
      selectedModelIds,
      manualModelIds,
      removedModelIds: [],
      clearExistingApiKeys: false,
      expectedRevision:
        modelIdsQuery.data?.revision ?? statusQuery.data?.revision ?? null,
    } satisfies WorkBuddySaveRequest;

    Object.freeze(request.selectedModelIds);
    Object.freeze(request.manualModelIds);
    Object.freeze(request.removedModelIds);
    return Object.freeze(request);
  };

  const startSave = () => {
    if (writeLock.current || writesPaused || localWritesBlockedRef.current)
      return;
    const draftIds = collectDraftIds();
    const hasDraft = draftIds.length > 0;
    if (!hasDraft) {
      show("draft", {
        tone: "error",
        title: "请至少添加一个模型 ID",
      });
      focusControl(manualModelsInputRef.current);
      return;
    }
    if (!validateConnection()) return;
    const status = statusQuery.data;
    if (!status) return;
    const submittedRevision = draftCommit.captureRevision();
    const request = buildSaveRequest(draftIds);
    const submittedApiKey = request.apiKey.trim();
    if (
      submittedApiKey &&
      [...request.selectedModelIds, ...request.manualModelIds].some((modelId) =>
        modelId.trim().includes(submittedApiKey),
      )
    ) {
      clearApiKey();
      show("draft", {
        tone: "error",
        title: "模型 ID 不能包含 API Key",
        description: "请检查模型 ID 后重试。",
      });
      focusControl(manualModelsInputRef.current);
      return;
    }
    setWorkBuddyWriteTargets([
      {
        path: status.path,
        backupPath: status.backupPath,
        exists: status.exists,
      },
    ]);
    setDraftModelIds(draftIds);
    setManualDraft("");
    void createSavePlan(request, submittedRevision);
  };

  const createSavePlan = async (
    request: WorkBuddySaveRequest,
    submittedRevision: number,
  ) => {
    if (writeLock.current || writesPaused || localWritesBlockedRef.current)
      return;
    const generation = writeGeneration.current;
    writeLock.current = true;
    submittedRevisionRef.current = submittedRevision;
    submittedSourceModeRef.current = sourceModeRef.current;
    setBusy("save");
    clear();
    setSaveCredentialError(null);
    setWorkBuddySavePreviewError(null);
    let nextPlan: ChangePlan;
    try {
      nextPlan = await ports.changePlans.createWorkBuddySavePlan(request);
    } catch (cause) {
      const code = changePlanErrorCode(cause);
      writeLock.current = false;
      if (mountedRef.current) {
        setBusy(null);
        if (generation !== writeGeneration.current) return;
        if (isCredentialChangePlanErrorCode(code)) {
          setWorkBuddySaveRequest(null);
          setWorkBuddySavePlan(null);
          setWorkBuddySavePreviewError(null);
          presentCredentialError(code);
        } else {
          workBuddySaveRequestRef.current = request;
          setWorkBuddySaveRequest(request);
          setWorkBuddySavePlan(null);
          setWorkBuddySavePreviewError({ code });
        }
      }
      return;
    }
    if (
      !mountedRef.current ||
      generation !== writeGeneration.current ||
      !draftCommit.isCurrentRevision(submittedRevision)
    ) {
      writeLock.current = false;
      if (mountedRef.current) setBusy(null);
      return;
    }
    workBuddySaveRequestRef.current = request;
    setWorkBuddySaveRequest(request);
    setWorkBuddySavePlan(nextPlan);
    setBusy(null);
    writeLock.current = false;
  };

  const handleWorkBuddySaveDismiss = () => {
    workBuddySaveRequestRef.current = null;
    setWorkBuddySaveRequest(null);
    setWorkBuddySavePlan(null);
    setWorkBuddySavePreviewError(null);
    setWorkBuddyWriteTargets([]);
    if (!writesBlocked && !localWritesBlockedRef.current) {
      writeLock.current = false;
    }
    if (mountedRef.current) setBusy(null);
  };

  const handleWorkBuddySavePlanChange = (plan: ChangePlan | null) => {
    if (plan && !workBuddySaveRequestRef.current) return;
    setWorkBuddySavePlan(plan);
    if (plan) setWorkBuddySavePreviewError(null);
  };

  const handleUnobservedWorkBuddyApply = (job: ChangeJobSnapshot | null) => {
    if (job) {
      void queryClient.invalidateQueries({
        queryKey: featureKeys.workbuddyStatus,
      });
      void queryClient.invalidateQueries({
        queryKey: featureKeys.workbuddyModelIds,
      });
    }
    if (!job || isActiveJobStatus(job.status) || hasUnconfirmedAuthority(job)) {
      blockUnconfirmed();
      if (!mountedRef.current) return;
      show("save", {
        tone: "warning",
        title: "无法确认当前配置",
        description: "请重新打开页面并检查当前设置后再保存。",
      });
    } else if (job.status === "succeeded" || job.status === "warning") {
      markFirstUseGuideCompleted(queryClient, ports);
      notifyWorkBuddyUndoOnce(job.snapshotId, "保存 WorkBuddy 模型配置");
    }
  };

  const handleWorkBuddySaveTerminal = (job: ChangeJobSnapshot) => {
    const submittedRevision = submittedRevisionRef.current;
    const submittedSourceMode = submittedSourceModeRef.current;
    const unconfirmed = hasUnconfirmedAuthority(job);
    if (unconfirmed) blockUnconfirmed();
    const applied =
      !unconfirmed && (job.status === "succeeded" || job.status === "warning");
    // The native snapshot exists once the job is applied. Offer undo now so
    // leaving during the reread below cannot drop it.
    if (applied) {
      notifyWorkBuddyUndoOnce(job.snapshotId, "保存 WorkBuddy 模型配置");
    }
    void (async () => {
      const rereadConfirmed = await refreshAuthoritativeState();
      if (!mountedRef.current) return;
      if (unconfirmed) {
        show("save", {
          tone: "warning",
          title: "无法确认当前配置",
          description: rereadConfirmed
            ? "已刷新当前设置，请检查后再保存。"
            : "请重新打开页面并检查当前设置后再保存。",
        });
        return;
      }
      if (applied) {
        markFirstUseGuideCompleted(queryClient, ports);
        if (rereadConfirmed) {
          if (
            sourceModeRef.current === submittedSourceMode &&
            draftCommit.isCurrentRevision(submittedRevision)
          ) {
            draftCommit.commitRevision(submittedRevision);
            clearApiKey();
            setDraftModelIds([]);
            setManualDraft("");
            setFetchedSourceIds(new Set());
            setTruncated(false);
            setDraftSearch("");
            focusSavedReceipt(job);
          }
        }
        show("save", {
          tone: rereadConfirmed ? "info" : "warning",
          title: "WorkBuddy 模型配置已保存",
          description: rereadConfirmed
            ? "当前设置已更新。请在 WorkBuddy 中检查模型列表。"
            : "设置已保存，但暂时无法刷新页面。请重新打开后检查。",
        });
        writeLock.current = false;
        return;
      }
      show("save", {
        tone:
          job.resultCode === "writer_failed_baseline_restored"
            ? "error"
            : "warning",
        title:
          job.resultCode === "writer_failed_baseline_restored"
            ? "保存失败，已恢复原配置"
            : "保存未完成",
        description: rereadConfirmed
          ? "已刷新当前设置，请检查后重试。"
          : "请重新打开页面并检查当前设置后重试。",
      });
      writeLock.current = false;
    })();
  };

  const deleteExistingModel = async (modelId: string) => {
    if (writeLock.current || writesPaused || localWritesBlockedRef.current)
      return;
    const generation = writeGeneration.current;
    writeLock.current = true;
    setBusy("delete");
    dismiss("existing");
    const selectedModelIds: string[] = [];
    const manualModelIds: string[] = [];
    const removedModelIds = [modelId];
    const request = {
      baseUrl: "",
      apiKey: "",
      allowNoApiKey: false,
      selectedModelIds,
      manualModelIds,
      removedModelIds,
      clearExistingApiKeys: false,
      expectedRevision:
        modelIdsQuery.data?.revision ?? statusQuery.data?.revision ?? null,
    } satisfies WorkBuddySaveRequest;
    Object.freeze(request.selectedModelIds);
    Object.freeze(request.manualModelIds);
    Object.freeze(request.removedModelIds);

    let notice: Notice | null = null;
    try {
      let result = await ports.workbuddy.saveModels(request);
      if (result.state === "overwrite_confirmation_required" && result.token) {
        if (!mountedRef.current || generation !== writeGeneration.current)
          return;
        result = await ports.workbuddy.saveModels({
          ...request,
          overwriteToken: result.token,
        });
      }
      if (!mountedRef.current) return;
      switch (result.state) {
        case "saved":
          setPendingDeleteId(null);
          notifyWorkBuddyUndoOnce(result.snapshotId, "更新 WorkBuddy 模型配置");
          notice = { tone: "info", title: "已删除该模型配置" };
          break;
        case "concurrent_modification":
          notice = {
            tone: "warning",
            title: "配置已被其他操作修改",
            description: "已刷新当前设置，请检查后再删除。",
          };
          break;
        case "overwrite_confirmation_required":
          notice = {
            tone: "error",
            title: "删除确认已失效",
            description: "请刷新当前设置后重新删除。",
          };
          break;
      }
    } catch {
      if (mountedRef.current) {
        notice = {
          tone: "error",
          title: "删除失败",
          description: "请刷新当前设置后重试。",
        };
      }
    } finally {
      await refreshAuthoritativeState();
      if (mountedRef.current && notice) show("existing", notice);
      if (mountedRef.current) setBusy(null);
      writeLock.current = false;
    }
  };

  const modelIds = modelIdsQuery.data?.ids ?? EMPTY_MODEL_IDS;
  const filteredExistingIds = useMemo(
    () => filterModelIds(modelIds, existingSearch),
    [modelIds, existingSearch],
  );
  const filteredDraftIds = useMemo(
    () => filterModelIds(draftModelIds, draftSearch),
    [draftModelIds, draftSearch],
  );
  const loading = statusQuery.isLoading || modelIdsQuery.isLoading;
  const readFailed = statusQuery.isError || modelIdsQuery.isError;

  return (
    <CatalogDetail
      className="fy-models-config-panel"
      ariaLabel="WorkBuddy 模型配置"
    >
      <ModelsPanelHeader title="WorkBuddy" pending={draftCommit.pending}>
        <Button
          ref={saveButtonRef}
          className="fy-control-button-primary fy-models-commit-button"
          disabled={
            sourceMode !== "api" ||
            subscriptionWriting ||
            writesPaused ||
            busy !== null ||
            loading ||
            readFailed ||
            Boolean(
              workBuddySaveRequest ||
                workBuddySavePlan ||
                workBuddySavePreviewError,
            )
          }
          onClick={startSave}
        >
          {busy === "save" ? "保存中…" : "保存并应用"}
        </Button>
      </ModelsPanelHeader>
      {recheckFeedback && !recheckFeedback.ok ? (
        <InlineNotice tone="warning">
          <p>{recheckFeedback.message}</p>
          {recheckFeedback.requiresExplicitConfirm ? (
            <div className="fy-models-actions">
              <Button
                disabled={
                  busy !== null ||
                  planWriting ||
                  subscriptionWriting ||
                  Boolean(
                    workBuddySaveRequest ||
                      workBuddySavePlan ||
                      workBuddySavePreviewError,
                  )
                }
                onClick={() => void handleRecheckBlocked(recheckFeedback)}
              >
                我已核对文件，解除限制
              </Button>
            </div>
          ) : null}
        </InlineNotice>
      ) : null}
      {writesPaused && (
        <InlineNotice tone="warning">
          当前设置状态待核对，已暂停修改。
          {onRecoverWrites ? (
            <>
              请点击“重新检查”核对最新配置。
              <div className="fy-models-actions">
                <Button
                  disabled={
                    busy !== null ||
                    planWriting ||
                    subscriptionWriting ||
                    Boolean(
                      workBuddySaveRequest ||
                        workBuddySavePlan ||
                        workBuddySavePreviewError,
                    )
                  }
                  onClick={() => void handleRecheckBlocked()}
                >
                  重新检查
                </Button>
              </div>
            </>
          ) : (
            "请在「一键配置主流大模型」中重新检查 WorkBuddy。"
          )}
        </InlineNotice>
      )}
      <div className="fy-models-inline-fields" aria-label="WorkBuddy 配置来源">
        <Button
          aria-pressed={sourceMode === "api"}
          disabled={
            subscriptionWriting ||
            busy !== null ||
            Boolean(workBuddySaveRequest)
          }
          onClick={() => {
            setSaveCredentialError(null);
            setSourceMode("api");
          }}
        >
          API Key 配置
        </Button>
        {showSubscription && (
          <Button
            aria-pressed={sourceMode === "subscription"}
            disabled={
              writesPaused ||
              subscriptionWriting ||
              busy !== null ||
              Boolean(workBuddySaveRequest)
            }
            onClick={() => {
              setSaveCredentialError(null);
              setSourceMode("subscription");
            }}
          >
            账号订阅
          </Button>
        )}
        <ChangePlanReceipts
          buttonRef={receiptButtonRef}
          active={active}
          operation={
            sourceMode === "subscription"
              ? "workbuddy_subscription_save"
              : "workbuddy_models_save"
          }
        />
      </div>
      <div hidden={sourceMode !== "subscription"}>
        <WorkBuddySubscriptionSection
          active={active && sourceMode === "subscription"}
          onPlanWriting={onPlanWriting}
          disabled={
            loading ||
            readFailed ||
            writesPaused ||
            subscriptionWriting ||
            busy !== null ||
            Boolean(workBuddySaveRequest)
          }
          writeTargets={
            statusQuery.data
              ? [
                  {
                    path: statusQuery.data.path,
                    backupPath: statusQuery.data.backupPath,
                    exists: statusQuery.data.exists,
                  },
                ]
              : []
          }
          onBeginWrite={() => {
            if (
              writeLock.current ||
              writesPaused ||
              localWritesBlockedRef.current ||
              !active
            )
              return false;
            writeLock.current = true;
            setSubscriptionWriting(true);
            return true;
          }}
          onEndWrite={() => {
            writeLock.current = false;
            setSubscriptionWriting(false);
          }}
          onUnconfirmed={() => {
            blockUnconfirmed();
            if (mountedRef.current) {
              // The page now guards further writes until the target is reviewed.
              writeLock.current = false;
              setSubscriptionWriting(false);
            }
          }}
          onApplyStart={rememberSave}
          onSaved={(job) => {
            if (sourceModeRef.current === "subscription")
              focusSavedReceipt(job);
            void refreshAuthoritativeState();
          }}
        />
      </div>
      <div hidden={sourceMode !== "api"}>
        {(() => {
          const credentialErrorPresentation =
            describeChangePlanCredentialError(saveCredentialError);
          return credentialErrorPresentation ? (
            <div
              ref={saveFeedbackRef}
              tabIndex={-1}
              className="fy-models-save-feedback"
              data-testid="workbuddy-save-feedback"
              aria-live="assertive"
              aria-atomic="true"
            >
              <InlineNotice tone="error">
                <div className="fy-models-save-feedback-body">
                  <strong>{credentialErrorPresentation.title}</strong>
                  <p>{credentialErrorPresentation.description}</p>
                  <div className="fy-models-actions">
                    {credentialErrorPresentation.action.kind !==
                    "recheck_credential" ? (
                      <Button
                        disabled={busy !== null}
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
                      disabled={busy !== null || writesPaused}
                      onClick={startSave}
                    >
                      {credentialErrorPresentation.retryLabel}
                    </Button>
                  </div>
                </div>
              </InlineNotice>
            </div>
          ) : null;
        })()}
        <FieldFeedback id="workbuddy-save-error" notice={notices.save} />
        <WorkBuddySavePlanWorkspace
          saveButtonRef={saveButtonRef}
          key={workBuddySavePlan?.planId ?? "workbuddy-save-preview"}
          active={active}
          onPlanWriting={reportPlanWriting}
          canApply={!writesPaused && busy === null}
          onApplyStart={() => {
            rememberSave(workBuddySavePlan?.planId);
            writeLock.current = true;
          }}
          onUnobservedApply={handleUnobservedWorkBuddyApply}
          writeTargets={workBuddyWriteTargets}
          request={workBuddySaveRequest}
          plan={workBuddySavePlan}
          previewError={workBuddySavePreviewError}
          onApplyError={(code) => {
            if (!writesBlocked && !localWritesBlockedRef.current) {
              writeLock.current = false;
            }
            if (!mountedRef.current) return;
            if (isCredentialChangePlanErrorCode(code)) {
              handleWorkBuddySaveDismiss();
              presentCredentialError(code);
            }
          }}
          onCredentialAction={handleCredentialAction}
          onPlanChange={handleWorkBuddySavePlanChange}
          onTerminal={handleWorkBuddySaveTerminal}
          onDismiss={handleWorkBuddySaveDismiss}
        />

        {loading && <Spinner label="正在读取 WorkBuddy 状态" />}
        {readFailed && (
          <InlineNotice tone="error">
            暂时无法读取 WorkBuddy 配置，请重试。
          </InlineNotice>
        )}
        <ModelsExistingSection
          title="当前已有的第三方模型 ID"
          countLabel="已有第三方模型数量"
          count={modelIds.length}
          open={existingOpen}
          onOpenChange={setExistingOpen}
          testId="workbuddy-model-ids"
          toggleTestId="workbuddy-status"
          invalid={isErrorNotice(notices.existing)}
          ariaLabel="当前已有的第三方模型 ID"
        >
          {modelIds.length > 0 ? (
            <ModelSearchField
              id="workbuddy-existing-search"
              label="搜索已有模型"
              value={existingSearch}
              onChange={setExistingSearch}
            />
          ) : null}
          <GroupedModelChips
            ids={filteredExistingIds}
            disableCollapse={Boolean(existingSearch.trim())}
            removable
            removeDisabled={
              writesPaused ||
              !!workBuddySaveRequest ||
              busy !== null ||
              loading ||
              readFailed
            }
            removeOriginRef={deleteOriginRef}
            onRemove={(modelId) => {
              if (
                writesPaused ||
                workBuddySaveRequest ||
                busy !== null ||
                writeLock.current
              )
                return;
              setPendingDeleteId(modelId);
            }}
            renderTrailing={(modelId) => (
              <InlineModelProbeButton
                target="workbuddy"
                modelId={modelId}
                configRevision={`${statusQuery.dataUpdatedAt}:${modelIdsQuery.dataUpdatedAt}`}
                disabled={busy !== null || loading || readFailed}
              />
            )}
            emptyLabel={
              existingSearch.trim()
                ? "没有匹配的模型 ID"
                : "还没有找到已配置的模型 ID"
            }
          />
          <FieldFeedback
            id="workbuddy-existing-error"
            notice={notices.existing}
          />
        </ModelsExistingSection>

        <ModelsSection
          title="连接设置"
          titleId="workbuddy-connection-title"
          invalid={
            isErrorNotice(notices.baseUrl) || isErrorNotice(notices.apiKey)
          }
        >
          <div className="fy-models-form">
            <label className="fy-control-field">
              服务地址
              <Input
                ref={baseUrlInputRef}
                disabled={planWriting}
                id="workbuddy-base-url"
                name="workbuddy-base-url"
                type="url"
                value={baseUrl}
                onChange={(event) => {
                  setBaseUrl(event.target.value);
                  markDraftChanged();
                  dismiss("baseUrl");
                }}
                placeholder="https://gateway.example/v1"
                autoComplete="off"
                spellCheck={false}
                aria-invalid={isErrorNotice(notices.baseUrl)}
                aria-describedby={
                  notices.baseUrl ? "workbuddy-base-url-error" : undefined
                }
              />
              <FieldFeedback
                id="workbuddy-base-url-error"
                notice={notices.baseUrl}
              />
            </label>
            <div className="fy-control-field">
              <label htmlFor="workbuddy-api-key">API Key</label>
              <SecretInput
                ref={apiKeyInputRef}
                disabled={planWriting}
                id="workbuddy-api-key"
                name="workbuddy-api-key"
                value={apiKey}
                onChange={(event) => {
                  setApiKey(event.target.value);
                  dismiss("apiKey");
                }}
                autoComplete="off"
                spellCheck={false}
                aria-invalid={isErrorNotice(notices.apiKey)}
                aria-describedby={
                  notices.apiKey ? "workbuddy-api-key-error" : undefined
                }
                revealLabel="显示 API Key"
                hideLabel="隐藏 API Key"
              />
              <FieldFeedback
                id="workbuddy-api-key-error"
                notice={notices.apiKey}
              />
            </div>
            <NoApiKeyOption
              checked={allowNoApiKey}
              onCheckedChange={(checked) => {
                setAllowNoApiKey(checked);
                markDraftChanged();
                if (checked) dismiss("apiKey");
              }}
              disabled={busy !== null || planWriting}
            />
          </div>
        </ModelsSection>

        <section
          className="fy-models-draft"
          data-testid="workbuddy-draft-models"
          data-invalid={isErrorNotice(notices.draft) || undefined}
          aria-label="待保存的模型 ID"
        >
          <h3>待保存的模型 ID</h3>
          {truncated ? (
            <p className="fy-models-muted">已达到可显示的模型数量上限。</p>
          ) : null}
          {draftModelIds.length > 0 ? (
            <ModelSearchField
              id="workbuddy-draft-search"
              label="搜索待保存模型"
              value={draftSearch}
              onChange={setDraftSearch}
            />
          ) : null}
          <GroupedModelChips
            ids={filteredDraftIds}
            disableCollapse={Boolean(draftSearch.trim())}
            removable
            removeDisabled={busy !== null || planWriting}
            onRemove={(modelId) => {
              setDraftModelIds((current) =>
                current.filter((id) => id !== modelId),
              );
              markDraftChanged();
            }}
            emptyLabel={
              draftSearch.trim()
                ? "没有匹配的模型 ID"
                : "尚未添加模型。可拉取远程模型，或手动填入模型 ID。"
            }
          />
          <div className="fy-models-action-block">
            <div className="fy-models-actions">
              <ModelConnectivityTest
                searchId="workbuddy-probe-search"
                modelIds={draftModelIds}
                targetLabel="WorkBuddy"
                protocolLabel="OpenAI Chat Completions"
                disabled={busy !== null && busy !== "reachability"}
                resetVersion={draftCommit.resetVersion}
                onPrepare={validateConnection}
                onBusyChange={(probing) =>
                  setBusy(probing ? "reachability" : null)
                }
                onStatus={(requestId) =>
                  ports.workbuddy.getModelProbeStatus(requestId)
                }
                onCancel={(requestId) =>
                  ports.workbuddy.cancelModelProbe(requestId)
                }
                onProbe={(modelId, requestId) =>
                  ports.workbuddy.checkModel({
                    requestId,
                    app: "workbuddy",
                    baseUrl: baseUrl.trim(),
                    apiKey: apiKeyRef.current.trim(),
                    modelId,
                  })
                }
              />
              <Button
                disabled={busy !== null || planWriting}
                onClick={() => void fetchModels()}
              >
                {busy === "fetch" ? "读取中…" : "拉取模型"}
              </Button>
              <Button
                className="fy-control-button-danger"
                disabled={
                  busy !== null || planWriting || draftModelIds.length === 0
                }
                onClick={clearDraftModels}
              >
                清除所有模型
              </Button>
            </div>
            <FieldFeedback id="workbuddy-fetch-error" notice={notices.fetch} />
          </div>
          <div className="fy-models-manual-row">
            <label className="fy-control-field fy-models-manual-field">
              自定义模型 ID
              <Input
                ref={manualModelsInputRef}
                disabled={planWriting}
                id="workbuddy-manual-model-ids"
                name="workbuddy-manual-model-ids"
                value={manualDraft}
                onChange={(event) => {
                  setManualDraft(event.target.value);
                  markDraftChanged();
                  dismiss("draft");
                }}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    fillManualModels();
                  }
                }}
                placeholder="输入模型 ID，多个用逗号分隔"
                autoComplete="off"
                spellCheck={false}
                aria-invalid={isErrorNotice(notices.draft)}
                aria-describedby={
                  notices.draft ? "workbuddy-draft-error" : undefined
                }
              />
            </label>
            <Button
              disabled={busy !== null || planWriting}
              onClick={fillManualModels}
            >
              填入
            </Button>
          </div>
          <FieldFeedback id="workbuddy-draft-error" notice={notices.draft} />
          <p className="fy-models-muted">
            {draftModelIds.length > 0
              ? `已选择 ${draftModelIds.length} 个模型，尚未保存。`
              : "已选择 0 个模型"}
          </p>
        </section>

        <Dialog
          open={pendingDeleteId !== null}
          originRef={deleteOriginRef}
          onOpenChange={(open) => {
            if (!open && busy !== "delete") setPendingDeleteId(null);
          }}
          title="确认删除模型"
          description="模型配置删除后无法恢复。"
          actions={
            <>
              <Button
                disabled={busy === "delete"}
                onClick={() => setPendingDeleteId(null)}
              >
                取消
              </Button>
              <Button
                className="fy-control-button-danger"
                disabled={
                  writesPaused || busy === "delete" || pendingDeleteId === null
                }
                onClick={() => {
                  if (pendingDeleteId)
                    void deleteExistingModel(pendingDeleteId);
                }}
              >
                {busy === "delete" ? "删除中…" : "确认删除"}
              </Button>
            </>
          }
        >
          {pendingDeleteId ? (
            <p>
              将删除 <code>{pendingDeleteId}</code>。
            </p>
          ) : null}
        </Dialog>
      </div>
    </CatalogDetail>
  );
}
