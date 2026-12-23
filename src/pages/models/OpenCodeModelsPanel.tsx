import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";

import { useFeatures } from "../../shared/features/provider";
import { isChangeSnapshotId } from "../../shared/features/change-snapshots";
import { notifyUndoableChange } from "../../shared/features/change-snapshots-ui/undoToastStore";
import {
  markFirstUseGuideCompleted,
  useOpenCodeModelSnapshot,
} from "../../shared/features/queries";
import type {
  ModelWriteTarget,
  OpenCodeSaveModelsRequest,
} from "../../shared/features/types";
import { CatalogDetail } from "../../shared/ui/catalog";
import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import { extractTargetReceipt } from "../../shared/features/write-receipts";
import {
  Badge,
  InlineNotice,
  Input,
  SecretInput,
  Spinner,
} from "../../shared/ui/primitives";
import {
  FieldFeedback,
  focusControl,
  isErrorNotice,
  ModelsSection,
  useFieldNotices,
  type Notice,
} from "./feedback";
import { GroupedModelChips, ModelSearchField } from "./modelChips";
import { InlineModelProbeButton } from "../../shared/features/controls/InlineModelProbeButton";
import { ModelConnectivityTest } from "./ModelConnectivityTest";
import {
  ModelsPanelHeader,
  ModelsExistingSection,
  NoApiKeyOption,
  useModelsDraftCommit,
} from "./modelsShared";
import { isHttpUrl, parseManualModelIds } from "./quickSetup";
import { XaiSubscriptionSection } from "./XaiSubscriptionSection";
import { OpenCodeSubscriptionRestore } from "./OpenCodeSubscriptionRestore";
import { isManagedOpenCodeProvider } from "../../shared/features/models";
import {
  addUniqueModelIds,
  filterModelIds,
  nativeErrorCode,
} from "./workBuddyModels";
import {
  buildOpenCodeWriteRequest,
  describeReceiptOutcome,
  supersededWrite,
  type BlockedWriteRecord,
  type WriteOutcomeView,
} from "./writeReceipts";
import {
  confirmReviewedTarget,
  reconcileTargetAuthority,
  type TargetReconciliationResult,
} from "./writeReconcile";

const EMPTY_MODEL_IDS: readonly string[] = [];

type NoticeField =
  | "baseUrl"
  | "apiKey"
  | "fetch"
  | "draft"
  | "save"
  | "existing";

export function OpenCodeModelsPanel({
  active,
  writesBlocked,
  blockedRecord,
  onBlockWrites,
  onRecoverWrites,
}: {
  active: boolean;
  writesBlocked: boolean;
  blockedRecord?: BlockedWriteRecord;
  onBlockWrites: (record?: Omit<BlockedWriteRecord, "target">) => void;
  onRecoverWrites?: () => void;
}) {
  const { ports } = useFeatures();
  const queryClient = useQueryClient();
  const snapshotQuery = useOpenCodeModelSnapshot(active);
  const [subscriptionEpoch, setSubscriptionEpoch] = useState(0);
  const [providerSelection, setProviderSelection] = useState<string>();
  const providerSelectionRef = useRef(providerSelection);
  useEffect(() => {
    providerSelectionRef.current = providerSelection;
  }, [providerSelection]);
  const selectionEpochRef = useRef(0);
  const [pendingProviderSelection, setPendingProviderSelection] = useState<
    string | null
  >(null);
  const providerSelectRef = useRef<HTMLSelectElement>(null);
  const [providerNameDraft, setProviderNameDraft] = useState<string | null>(
    null,
  );
  const [baseUrl, setBaseUrl] = useState("");
  const [apiKey, setApiKeyState] = useState("");
  const apiKeyRef = useRef("");
  const [allowNoApiKey, setAllowNoApiKey] = useState(false);
  const [manualDraft, setManualDraft] = useState("");
  const [draftModelIds, setDraftModelIds] = useState<string[]>([]);
  const [fetchedModels, setFetchedModels] = useState<{
    target: string;
    revision: string | null;
    ids: string[];
    truncated: boolean;
  } | null>(null);
  const fetchEpoch = useRef(0);
  const [fetchedSearch, setFetchedSearch] = useState("");
  const [ownedByById, setOwnedByById] = useState<Record<string, string>>({});
  const [existingSearch, setExistingSearch] = useState("");
  const [draftSearch, setDraftSearch] = useState("");
  const [existingOpen, setExistingOpen] = useState(false);
  const [busy, setBusy] = useState<
    "fetch" | "save" | "delete" | "reachability" | "subscription" | null
  >(null);
  const { notices, show, clear, dismiss } = useFieldNotices<NoticeField>();
  const [saveOutcomeView, setSaveOutcomeView] =
    useState<WriteOutcomeView | null>(null);
  const [showSaveDetails, setShowSaveDetails] = useState(false);
  const [recheckFeedback, setRecheckFeedback] =
    useState<TargetReconciliationResult | null>(null);
  const [pendingDeleteId, setPendingDeleteId] = useState<string | null>(null);
  const deleteOriginRef = useRef<HTMLElement | null>(null);
  const writeLock = useRef(false);
  const mountedRef = useRef(true);
  const currentBlock = useRef({ record: blockedRecord });
  useLayoutEffect(() => {
    const previous = currentBlock.current.record;
    if (previous === blockedRecord) return;
    currentBlock.current = { record: blockedRecord };
    setPendingDeleteId(null);
    setRecheckFeedback(null);
    setShowSaveDetails(false);
    if (previous) dismiss("existing");
    if (previous || saveOutcomeView?.blocksWrites === false) {
      setSaveOutcomeView(null);
      dismiss("save");
    }
  }, [blockedRecord, dismiss, saveOutcomeView]);
  const baseUrlInputRef = useRef<HTMLInputElement>(null);
  const apiKeyInputRef = useRef<HTMLInputElement>(null);
  const manualModelsInputRef = useRef<HTMLInputElement>(null);
  const draftCommit = useModelsDraftCommit();

  const hasManagedProjection =
    snapshotQuery.data?.providers.some((item) =>
      isManagedOpenCodeProvider(item.id),
    ) ?? false;
  const canEditProviders =
    snapshotQuery.data?.canEditProviders ?? !hasManagedProjection;
  const apiWritesBlocked = writesBlocked || !canEditProviders;
  const providers = (snapshotQuery.data?.providers ?? []).filter(
    (provider) => !isManagedOpenCodeProvider(provider.id),
  );
  const defaultProvider =
    providers.find((provider) => provider.editable) ?? providers[0];
  const selectedTarget =
    providerSelection ??
    (defaultProvider ? `existing:${defaultProvider.id}` : "new");
  const selectedTargetRef = useRef(selectedTarget);
  useEffect(() => {
    selectedTargetRef.current = selectedTarget;
  }, [selectedTarget]);
  const selectedProviderId = selectedTarget.startsWith("existing:")
    ? selectedTarget.slice(9)
    : null;
  const currentProvider = providers.find(
    (provider) => provider.id === selectedProviderId,
  );
  const modelIds = currentProvider?.modelIds ?? EMPTY_MODEL_IDS;
  const readOnlyProvider = currentProvider?.editable === false;
  const providerName = providerNameDraft ?? currentProvider?.name ?? "";
  const snapshotRevision = snapshotQuery.data?.revision ?? null;
  const currentFetchedModels =
    fetchedModels?.target === selectedTarget &&
    fetchedModels.revision === snapshotRevision
      ? fetchedModels
      : null;
  const candidateIds = (currentFetchedModels?.ids ?? []).filter(
    (id) => !modelIds.includes(id),
  );
  const writeTargets: readonly ModelWriteTarget[] = snapshotQuery.data
    ? [
        {
          path: snapshotQuery.data.path,
          backupPath: snapshotQuery.data.backupPath,
          exists: snapshotQuery.data.exists,
        },
      ]
    : [];
  const beginSubscriptionWrite = () => {
    if (writeLock.current || writesBlocked || busy !== null) return false;
    writeLock.current = true;
    setBusy("subscription");
    return true;
  };
  const endSubscriptionWrite = () => {
    writeLock.current = false;
    if (mountedRef.current) setBusy(null);
  };

  const clearPendingSaveWrite = () => {
    if (!writesBlocked) {
      setSaveOutcomeView(null);
      setShowSaveDetails(false);
    }
  };

  const setApiKey = (value: string) => {
    apiKeyRef.current = value;
    setApiKeyState(value);
    clearPendingSaveWrite();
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

  useEffect(() => {
    fetchEpoch.current += 1;
  }, [active, selectedTarget, snapshotRevision]);

  const applyProviderSelection = (target: string) => {
    selectionEpochRef.current += 1;
    providerSelectionRef.current = target;
    setProviderSelection(target);
    setPendingProviderSelection(null);
    setProviderNameDraft(null);
    setBaseUrl("");
    clearApiKey();
    setAllowNoApiKey(false);
    setManualDraft("");
    setDraftModelIds([]);
    setFetchedModels(null);
    setFetchedSearch("");
    fetchEpoch.current += 1;
    setOwnedByById({});
    setExistingSearch("");
    setDraftSearch("");
    setPendingDeleteId(null);
    clearPendingSaveWrite();
    clear();
    draftCommit.markDirty();
    draftCommit.commitRevision(draftCommit.captureRevision());
  };

  const refreshAuthoritativeSnapshot = async (): Promise<{
    ok: boolean;
    data?: typeof snapshotQuery.data;
  }> => {
    try {
      const result = await snapshotQuery.refetch();
      return {
        ok: !result.isError && result.data !== undefined,
        data: result.data,
      };
    } catch {
      return { ok: false };
    }
  };

  const refreshAuthoritativeState = async (): Promise<boolean> =>
    (await refreshAuthoritativeSnapshot()).ok;

  const handleRecheckBlocked = async (review?: TargetReconciliationResult) => {
    if (writeLock.current || busy !== null) return;
    if (review && !blockedRecord) return;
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
              "opencode",
              blockedRecord,
              review,
              isCurrent,
            )
          : await reconcileTargetAuthority(
              ports,
              queryClient,
              "opencode",
              blockedRecord,
              isCurrent,
            );
      if (!isCurrent()) return;
      if (result.ok) {
        if (writesBlocked) onRecoverWrites?.();
        setSaveOutcomeView(null);
        setShowSaveDetails(false);
        dismiss("save");
      } else {
        setRecheckFeedback(result);
      }
    } finally {
      if (mountedRef.current) setBusy(null);
    }
  };

  const validateConnection = (reuseSaved = true): boolean => {
    const canReuse = reuseSaved && currentProvider?.editable === true;
    if ((!canReuse || baseUrl.trim()) && !isHttpUrl(baseUrl.trim())) {
      show("baseUrl", {
        tone: "error",
        title: "请输入有效的服务地址",
        description:
          "只带 /v1 的 https 接口地址（例如 https://api.deepseek.com/v1）",
      });
      focusControl(baseUrlInputRef.current);
      return false;
    }
    if (
      !apiKeyRef.current.trim() &&
      ((canReuse && baseUrl.trim()) || (!canReuse && !allowNoApiKey))
    ) {
      show("apiKey", {
        tone: "error",
        title: canReuse
          ? "填写服务地址时，请同时填写新的 API Key"
          : "请输入 API Key",
      });
      focusControl(apiKeyInputRef.current);
      return false;
    }
    return true;
  };

  const fetchModels = async () => {
    if (
      !active ||
      readOnlyProvider ||
      !snapshotQuery.data ||
      snapshotQuery.isError ||
      writeLock.current ||
      !validateConnection()
    )
      return;
    writeLock.current = true;
    const submittedEpoch = fetchEpoch.current;
    const submittedRevision = draftCommit.captureRevision();
    const isCurrentFetch = () =>
      mountedRef.current &&
      fetchEpoch.current === submittedEpoch &&
      draftCommit.isCurrentRevision(submittedRevision);
    setBusy("fetch");
    clear();
    try {
      const result = await ports.opencodeModels.fetchProviderModels({
        ...(selectedProviderId !== null
          ? {
              providerId: selectedProviderId,
              expectedRevision: snapshotRevision,
            }
          : {}),
        baseUrl: baseUrl.trim(),
        apiKey: apiKeyRef.current.trim(),
        allowNoApiKey,
      });
      if (!isCurrentFetch()) return;
      const ids = result.models.map((model) => model.id);
      const nextOwned: Record<string, string> = {};
      for (const model of result.models) {
        if (model.ownedBy) nextOwned[model.id] = model.ownedBy;
      }
      setOwnedByById((current) => ({ ...current, ...nextOwned }));
      setFetchedModels({
        target: selectedTarget,
        revision: snapshotRevision,
        ids,
        truncated: result.truncated,
      });
      show("fetch", {
        tone: result.truncated ? "warning" : "info",
        title: result.truncated
          ? "已达到可显示的模型数量上限"
          : `已读取 ${ids.length} 个模型`,
        description: "选择需要添加的模型后保存；已有模型保持不变。",
      });
    } catch (error) {
      if (isCurrentFetch()) {
        if (nativeErrorCode(error) === "OPENCODE_CONCURRENT_MODIFICATION") {
          show("fetch", {
            tone: "warning",
            title: "配置已被其他操作修改",
            description: "请检查当前设置后重新拉取模型。",
          });
          await refreshAuthoritativeState();
          return;
        }
        show("fetch", {
          tone: "error",
          title: "模型读取失败",
          description: "请检查服务状态，或重新填写地址和 API Key 后重试。",
        });
      }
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
    clearPendingSaveWrite();
    draftCommit.markDirty();
    dismiss("draft");
  };

  const buildSaveRequest = (
    draftIds: string[],
    removedModelIds: string[] = [],
  ): OpenCodeSaveModelsRequest => {
    const request = {
      providerId: selectedProviderId,
      providerName: providerName.trim(),
      baseUrl: baseUrl.trim(),
      apiKey: apiKeyRef.current.trim(),
      selectedModelIds: draftIds,
      removedModelIds,
      expectedRevision: snapshotQuery.data?.revision ?? null,
    } satisfies OpenCodeSaveModelsRequest;
    Object.freeze(request.selectedModelIds);
    Object.freeze(request.removedModelIds);
    return Object.freeze(request);
  };

  const blockUnconfirmedWrite = (
    view: WriteOutcomeView,
    request: OpenCodeSaveModelsRequest,
  ) => {
    if (!view.blocksWrites) return;
    const receipt = view.receipt;
    onBlockWrites({
      outcome:
        view.outcome === "rollback_failed" ? "rollback_failed" : "unknown",
      ...(receipt?.stage ? { stage: receipt.stage } : {}),
      ...(receipt?.reason ? { reason: receipt.reason } : {}),
      beforeRevision:
        receipt?.beforeRevision ?? request.expectedRevision ?? "missing",
      paths: writeTargets.map((item) => item.path),
    });
  };

  const saveRequest = async (
    request: OpenCodeSaveModelsRequest,
    submittedRevision: number,
  ) => {
    if (readOnlyProvider || writeLock.current || apiWritesBlocked) return;
    writeLock.current = true;
    const submittedSelectionEpoch = selectionEpochRef.current;
    const previousProviderIds = new Set(providers.map((item) => item.id));
    const session = currentBlock.current;
    setBusy("save");
    clear();
    setSaveOutcomeView(null);
    setShowSaveDetails(false);
    setRecheckFeedback(null);
    let saved = false;
    let savedRevision: string | null = null;
    let savedSnapshotId: string | null | undefined = null;
    let rereadNotice: { confirmed: Notice; unconfirmed: Notice } | null = null;
    // Always mint a fresh WriteRequest (new operationId) for each new or retried user submit
    // because Rust caches both Ok and Err outcomes per operationId.
    const initialWrite = buildOpenCodeWriteRequest(request);
    try {
      let result = await ports.opencodeModels.saveModels(request, initialWrite);
      if (
        result.state === "overwrite_confirmation_required" &&
        result.token &&
        !request.overwriteToken &&
        mountedRef.current &&
        currentBlock.current === session
      ) {
        const overwriteRequest: OpenCodeSaveModelsRequest = {
          ...request,
          overwriteToken: result.token,
        };
        const overwriteWrite = buildOpenCodeWriteRequest(overwriteRequest);
        result = await ports.opencodeModels.saveModels(
          overwriteRequest,
          overwriteWrite,
        );
      }
      if (
        supersededWrite(
          session,
          currentBlock.current,
          result.state === "saved" ? result.receipt : undefined,
        )
      )
        return;
      if (
        result.state === "saved" &&
        result.receipt &&
        result.receipt.outcome !== "confirmed"
      ) {
        const view = describeReceiptOutcome(result.receipt, {
          targetLabel: "OpenCode",
        });
        blockUnconfirmedWrite(view, request);
        if (mountedRef.current) {
          setSaveOutcomeView(view);
          show("save", view.notice);
        }
        return;
      }
      if (!mountedRef.current) return;
      switch (result.state) {
        case "saved":
          saved = true;
          savedRevision = result.revision;
          savedSnapshotId = result.snapshotId;
          rereadNotice = {
            confirmed: {
              tone: "info",
              title: "OpenCode 模型配置已保存",
              description: `共 ${result.modelCount} 个模型；新增 ${result.createdEntries}，更新 ${result.updatedEntries}。`,
            },
            unconfirmed: {
              tone: "warning",
              title: "暂时无法确认模型配置",
              description: "请重新打开模型页面并检查设置。",
            },
          };
          break;
        case "concurrent_modification":
          rereadNotice = {
            confirmed: {
              tone: "warning",
              title: "配置已被其他操作修改",
              description: "已刷新当前设置，请检查后再次提交。",
            },
            unconfirmed: {
              tone: "warning",
              title: "配置已被其他操作修改",
              description: "暂时无法刷新当前设置，请刷新后再次提交。",
            },
          };
          break;
        case "overwrite_confirmation_required":
          rereadNotice = {
            confirmed: {
              tone: "error",
              title: "覆盖确认已失效",
              description: "已刷新当前设置，请重新提交。",
            },
            unconfirmed: {
              tone: "error",
              title: "覆盖确认已失效",
              description: "暂时无法刷新当前设置，请刷新后重新提交。",
            },
          };
          break;
      }
    } catch (error) {
      const code = nativeErrorCode(error);
      const receipt = extractTargetReceipt(error);
      if (supersededWrite(session, currentBlock.current, receipt)) return;
      if (
        code === "OPENCODE_OVERWRITE_TOKEN_EXPIRED" ||
        code === "OPENCODE_OVERWRITE_TOKEN_INVALID"
      ) {
        if (mountedRef.current) {
          rereadNotice = {
            confirmed: {
              tone: "error",
              title: "覆盖确认已失效",
              description: "已刷新当前设置，请重新提交。",
            },
            unconfirmed: {
              tone: "error",
              title: "覆盖确认已失效",
              description: "暂时无法刷新当前设置，请刷新后重新提交。",
            },
          };
        }
      } else {
        const view = describeReceiptOutcome(receipt, {
          targetLabel: "OpenCode",
        });
        blockUnconfirmedWrite(view, request);
        if (mountedRef.current) {
          setSaveOutcomeView(view);
          setShowSaveDetails(false);
          show("save", view.notice);
        }
      }
    } finally {
      const reread = await refreshAuthoritativeSnapshot();
      const rereadConfirmed =
        reread.ok &&
        (!saved ||
          (Boolean(savedRevision) && reread.data?.revision === savedRevision));
      if (mountedRef.current && currentBlock.current === session && saved) {
        if (rereadConfirmed) {
          markFirstUseGuideCompleted(queryClient, ports);
          if (isChangeSnapshotId(savedSnapshotId)) {
            notifyUndoableChange({
              snapshotId: savedSnapshotId,
              summary: "保存 OpenCode 模型配置",
              apps: ["opencode"],
            });
          }
          if (
            selectionEpochRef.current === submittedSelectionEpoch &&
            draftCommit.isCurrentRevision(submittedRevision)
          ) {
            const addedProviders =
              request.providerId === null
                ? (reread.data?.providers ?? []).filter(
                    (item) =>
                      item.editable &&
                      !isManagedOpenCodeProvider(item.id) &&
                      !previousProviderIds.has(item.id),
                  )
                : [];
            const createdProvider =
              addedProviders.length === 1
                ? addedProviders[0]
                : addedProviders.find(
                    (item) => item.name === request.providerName,
                  );
            draftCommit.commitRevision(submittedRevision);
            clearApiKey();
            setDraftModelIds([]);
            setManualDraft("");
            setDraftSearch("");
            if (request.providerId !== null || createdProvider) {
              setBaseUrl("");
              setProviderNameDraft(null);
              setAllowNoApiKey(false);
              setFetchedModels(null);
              setFetchedSearch("");
              if (createdProvider && providerSelectionRef.current === "new") {
                providerSelectionRef.current = `existing:${createdProvider.id}`;
                setProviderSelection(`existing:${createdProvider.id}`);
              }
            }
          }
        } else {
          onBlockWrites({
            outcome: "unknown",
            stage: "Readback",
            reason: reread.data ? "external_change" : "readback_failed",
            beforeRevision: request.expectedRevision ?? "missing",
            paths: writeTargets.map((item) => item.path),
          });
        }
      }
      if (
        mountedRef.current &&
        currentBlock.current === session &&
        rereadNotice
      ) {
        show(
          "save",
          rereadConfirmed ? rereadNotice.confirmed : rereadNotice.unconfirmed,
        );
      }
      if (mountedRef.current) setBusy(null);
      writeLock.current = false;
    }
  };

  const startSave = () => {
    if (readOnlyProvider || writeLock.current || apiWritesBlocked) return;
    const draftIds = collectDraftIds();
    if (draftIds.length === 0) {
      show("draft", { tone: "error", title: "请至少添加一个模型 ID" });
      focusControl(manualModelsInputRef.current);
      return;
    }
    if (!validateConnection()) return;
    const snapshot = snapshotQuery.data;
    if (!snapshot) return;
    if (selectedProviderId === null && !providerName.trim()) {
      show("save", { tone: "error", title: "请填写新供应商名称" });
      return;
    }
    const revision = draftCommit.captureRevision();
    const request = buildSaveRequest(draftIds);
    setDraftModelIds(draftIds);
    setManualDraft("");
    void saveRequest(request, revision);
  };

  const deleteExistingModel = async (modelId: string) => {
    if (readOnlyProvider || writeLock.current || apiWritesBlocked) return;
    writeLock.current = true;
    setBusy("delete");
    dismiss("existing");
    const request = buildSaveRequest([], [modelId]);
    const session = currentBlock.current;
    let notice: Notice | null = null;
    try {
      const initialWrite = buildOpenCodeWriteRequest(request);
      let result = await ports.opencodeModels.saveModels(request, initialWrite);
      if (
        result.state === "overwrite_confirmation_required" &&
        result.token &&
        mountedRef.current &&
        currentBlock.current === session
      ) {
        const overwriteRequest: OpenCodeSaveModelsRequest = {
          ...request,
          overwriteToken: result.token,
        };
        const overwriteWrite = buildOpenCodeWriteRequest(overwriteRequest);
        result = await ports.opencodeModels.saveModels(
          overwriteRequest,
          overwriteWrite,
        );
      }
      if (
        supersededWrite(
          session,
          currentBlock.current,
          result.state === "saved" ? result.receipt : undefined,
        )
      )
        return;
      if (
        result.state === "saved" &&
        result.receipt &&
        result.receipt.outcome !== "confirmed"
      ) {
        const view = describeReceiptOutcome(result.receipt, {
          targetLabel: "OpenCode",
        });
        blockUnconfirmedWrite(view, request);
        if (mountedRef.current) show("existing", view.notice);
        return;
      }
      if (!mountedRef.current) return;
      switch (result.state) {
        case "saved":
          setPendingDeleteId(null);
          if (isChangeSnapshotId(result.snapshotId)) {
            notifyUndoableChange({
              snapshotId: result.snapshotId,
              summary: "更新 OpenCode 模型配置",
              apps: ["opencode"],
            });
          }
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
    } catch (error) {
      const receipt = extractTargetReceipt(error);
      if (supersededWrite(session, currentBlock.current, receipt)) return;
      const view = describeReceiptOutcome(receipt, {
        targetLabel: "OpenCode",
      });
      blockUnconfirmedWrite(view, request);
      if (mountedRef.current) show("existing", view.notice);
    } finally {
      await refreshAuthoritativeState();
      if (mountedRef.current && currentBlock.current === session && notice)
        show("existing", notice);
      if (mountedRef.current) setBusy(null);
      writeLock.current = false;
    }
  };

  const filteredExistingIds = filterModelIds(modelIds, existingSearch);
  const filteredDraftIds = useMemo(
    () => filterModelIds(draftModelIds, draftSearch),
    [draftModelIds, draftSearch],
  );
  const loading = snapshotQuery.isLoading;
  const readFailed = snapshotQuery.isError;

  return (
    <CatalogDetail
      className="fy-models-config-panel"
      ariaLabel="OpenCode 模型设置"
    >
      <ModelsPanelHeader title="OpenCode" pending={draftCommit.pending}>
        <Button
          className="fy-control-button-primary fy-models-commit-button"
          disabled={
            busy !== null ||
            loading ||
            readFailed ||
            readOnlyProvider ||
            apiWritesBlocked
          }
          onClick={startSave}
        >
          {busy === "save" ? "保存中…" : "保存并应用"}
        </Button>
      </ModelsPanelHeader>
      <FieldFeedback id="opencode-save-error" notice={notices.save} />
      {saveOutcomeView && (
        <div data-testid="opencode-write-outcome">
          <div className="fy-models-actions">
            <Badge tone={saveOutcomeView.badgeTone}>
              {saveOutcomeView.badgeLabel}
            </Badge>
            {saveOutcomeView.outcome === "not_written" ? (
              <>
                <Button
                  disabled={busy !== null}
                  onClick={() => setShowSaveDetails((prev) => !prev)}
                >
                  {showSaveDetails ? "收起设置信息" : "检查设置"}
                </Button>
                {saveOutcomeView.canRetryFresh && !apiWritesBlocked ? (
                  <Button
                    className="fy-control-button-primary"
                    disabled={busy !== null}
                    onClick={startSave}
                  >
                    重试
                  </Button>
                ) : (
                  <Button
                    disabled={busy !== null}
                    onClick={() => void handleRecheckBlocked()}
                  >
                    重新检查
                  </Button>
                )}
              </>
            ) : saveOutcomeView.outcome === "rollback_verified" ? (
              <>
                <Button
                  disabled={busy !== null}
                  onClick={() => setShowSaveDetails((prev) => !prev)}
                >
                  {showSaveDetails ? "收起详情" : "查看详情"}
                </Button>
                {!apiWritesBlocked ? (
                  <Button
                    className="fy-control-button-primary"
                    disabled={busy !== null}
                    onClick={startSave}
                  >
                    重试
                  </Button>
                ) : null}
              </>
            ) : saveOutcomeView.outcome === "rollback_failed" ? (
              <>
                <Button
                  disabled={busy !== null}
                  onClick={() => setShowSaveDetails((prev) => !prev)}
                >
                  {showSaveDetails ? "收起受影响文件" : "查看受影响文件"}
                </Button>
                <Button
                  className="fy-control-button-primary"
                  disabled={busy !== null}
                  onClick={() => void handleRecheckBlocked()}
                >
                  重新检查
                </Button>
              </>
            ) : (
              <Button
                className="fy-control-button-primary"
                disabled={busy !== null}
                onClick={() => void handleRecheckBlocked()}
              >
                重新检查
              </Button>
            )}
          </div>
          {showSaveDetails && snapshotQuery.data ? (
            <InlineNotice tone="info">
              {saveOutcomeView.stageLabel
                ? `中断阶段：${saveOutcomeView.stageLabel}。`
                : null}
              涉及文件：<code>{snapshotQuery.data.path}</code>。
            </InlineNotice>
          ) : null}
        </div>
      )}
      {recheckFeedback && !recheckFeedback.ok ? (
        <InlineNotice tone="warning">
          <p>{recheckFeedback.message}</p>
          {recheckFeedback.requiresExplicitConfirm ? (
            <div className="fy-models-actions">
              <Button
                disabled={busy !== null}
                onClick={() => void handleRecheckBlocked(recheckFeedback)}
              >
                我已核对文件，解除限制
              </Button>
            </div>
          ) : null}
        </InlineNotice>
      ) : null}
      {writesBlocked && (
        <InlineNotice tone="warning">
          当前设置状态待核对，已暂停修改。
          {onRecoverWrites ? (
            <>
              请点击“重新检查”核对最新配置。
              <div className="fy-models-actions">
                <Button
                  disabled={busy !== null}
                  onClick={() => void handleRecheckBlocked()}
                >
                  重新检查
                </Button>
              </div>
            </>
          ) : (
            "请重新打开模型页面后检查配置。"
          )}
        </InlineNotice>
      )}

      {(hasManagedProjection || !canEditProviders) && (
        <OpenCodeSubscriptionRestore
          canEditProviders={canEditProviders}
          disabled={
            busy !== null ||
            loading ||
            readFailed ||
            writesBlocked ||
            pendingProviderSelection !== null
          }
          writeTargets={writeTargets}
          onBeginWrite={beginSubscriptionWrite}
          onEndWrite={endSubscriptionWrite}
          onUnconfirmed={onBlockWrites}
          onRestored={() => {
            if (mountedRef.current) setSubscriptionEpoch((value) => value + 1);
          }}
        />
      )}

      {loading && <Spinner label="正在读取 OpenCode 模型设置" />}
      {readFailed && (
        <InlineNotice tone="error">
          暂时无法读取 OpenCode 配置，请重试。
        </InlineNotice>
      )}

      <label className="fy-control-field" htmlFor="opencode-provider-target">
        供应商
        <select
          ref={providerSelectRef}
          id="opencode-provider-target"
          className="fy-control-select"
          value={selectedTarget}
          disabled={
            busy !== null || loading || readFailed || pendingDeleteId !== null
          }
          onChange={(event) => {
            const target = event.target.value;
            if (draftCommit.pending) setPendingProviderSelection(target);
            else applyProviderSelection(target);
          }}
        >
          {providers.map((provider) => (
            <option key={provider.id} value={`existing:${provider.id}`}>
              {provider.name}
              {provider.editable ? "" : "（只读）"}
            </option>
          ))}
          <option value="new">新建自定义供应商</option>
        </select>
      </label>
      {providers.some((provider) => !provider.editable) &&
        !readOnlyProvider && (
          <InlineNotice tone="info">
            只读供应商：
            {providers
              .filter((provider) => !provider.editable)
              .map(
                (provider) =>
                  `${provider.name}（${provider.modelIds.length} 个模型）`,
              )
              .join("、")}
            。可在上方选择查看。
          </InlineNotice>
        )}

      {readOnlyProvider && (
        <InlineNotice tone="info">
          当前供应商使用内置或尚未支持的配置格式，模型仅供查看。请在 OpenCode
          中修改配置。
        </InlineNotice>
      )}

      <div
        className="fy-opencode-state-summary"
        data-testid="opencode-model-state-summary"
        aria-label="OpenCode 模型状态概览"
      >
        <Badge tone="neutral">已保存 {modelIds.length}</Badge>
        <Badge tone={draftModelIds.length > 0 ? "warning" : "neutral"}>
          待保存 {draftModelIds.length}
        </Badge>
        <Badge tone={candidateIds.length > 0 ? "accent" : "neutral"}>
          新拉取 {currentFetchedModels ? candidateIds.length : 0}
        </Badge>
      </div>

      <ModelsExistingSection
        title="当前已有的第三方模型 ID"
        countLabel="已有第三方模型数量"
        count={modelIds.length}
        open={existingOpen}
        onOpenChange={setExistingOpen}
        testId="opencode-model-ids"
        invalid={isErrorNotice(notices.existing)}
        ariaLabel="当前已有的第三方模型 ID"
      >
        {modelIds.length > 0 ? (
          <ModelSearchField
            id="opencode-existing-search"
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
            busy !== null ||
            loading ||
            readFailed ||
            readOnlyProvider ||
            apiWritesBlocked
          }
          removeOriginRef={deleteOriginRef}
          onRemove={(modelId) => {
            if (
              readOnlyProvider ||
              busy !== null ||
              writeLock.current ||
              apiWritesBlocked
            )
              return;
            setPendingDeleteId(modelId);
          }}
          renderTrailing={
            currentProvider
              ? (modelId) => (
                  <InlineModelProbeButton
                    target="opencode"
                    providerId={currentProvider.id}
                    modelId={modelId}
                    configRevision={`${snapshotRevision ?? ""}:${snapshotQuery.dataUpdatedAt}:${currentProvider.id}`}
                    disabled={busy !== null || loading || readFailed}
                  />
                )
              : undefined
          }
          emptyLabel={
            existingSearch.trim()
              ? "没有匹配的模型 ID"
              : "还没有找到已配置的模型 ID"
          }
        />
        <FieldFeedback id="opencode-existing-error" notice={notices.existing} />
      </ModelsExistingSection>

      {!readOnlyProvider && (
        <>
          <ModelsSection
            title="连接设置"
            titleId="opencode-connection-title"
            invalid={
              isErrorNotice(notices.baseUrl) || isErrorNotice(notices.apiKey)
            }
          >
            {currentProvider && (
              <p className="fy-models-muted">
                地址和 API Key 留空时，拉取与保存会沿用已保存的连接。
                如需更换服务地址，请同时填写新的 API Key。
              </p>
            )}
            <div className="fy-models-form">
              <label
                className="fy-control-field"
                htmlFor="opencode-provider-name"
              >
                供应商名称
                <Input
                  id="opencode-provider-name"
                  value={providerName}
                  onChange={(event) => {
                    setProviderNameDraft(event.target.value);
                    clearPendingSaveWrite();
                    draftCommit.markDirty();
                  }}
                  placeholder="FyAgent"
                  autoComplete="off"
                  spellCheck={false}
                />
              </label>
              <label className="fy-control-field" htmlFor="opencode-base-url">
                服务地址
                <Input
                  ref={baseUrlInputRef}
                  id="opencode-base-url"
                  type="url"
                  value={baseUrl}
                  onChange={(event) => {
                    setBaseUrl(event.target.value);
                    setFetchedModels(null);
                    clearPendingSaveWrite();
                    draftCommit.markDirty();
                    dismiss("baseUrl");
                  }}
                  placeholder={
                    currentProvider
                      ? "留空沿用已保存的服务地址"
                      : "https://gateway.example/v1"
                  }
                  autoComplete="off"
                  spellCheck={false}
                  aria-invalid={isErrorNotice(notices.baseUrl)}
                  aria-describedby={
                    notices.baseUrl ? "opencode-base-url-error" : undefined
                  }
                />
                <FieldFeedback
                  id="opencode-base-url-error"
                  notice={notices.baseUrl}
                />
              </label>
              <div className="fy-control-field">
                <label htmlFor="opencode-api-key">API Key</label>
                <SecretInput
                  ref={apiKeyInputRef}
                  id="opencode-api-key"
                  value={apiKey}
                  onChange={(event) => {
                    setApiKey(event.target.value);
                    setFetchedModels(null);
                    dismiss("apiKey");
                  }}
                  autoComplete="off"
                  spellCheck={false}
                  aria-invalid={isErrorNotice(notices.apiKey)}
                  aria-describedby={
                    notices.apiKey ? "opencode-api-key-error" : undefined
                  }
                  revealLabel="显示 API Key"
                  hideLabel="隐藏 API Key"
                  placeholder={
                    currentProvider ? "留空沿用已保存的 API Key" : undefined
                  }
                />
                <FieldFeedback
                  id="opencode-api-key-error"
                  notice={notices.apiKey}
                />
              </div>
              <NoApiKeyOption
                checked={allowNoApiKey}
                onCheckedChange={(checked) => {
                  setAllowNoApiKey(checked);
                  setFetchedModels(null);
                  clearPendingSaveWrite();
                  draftCommit.markDirty();
                  if (checked) dismiss("apiKey");
                }}
                disabled={busy !== null}
              />
            </div>
          </ModelsSection>

          <section
            className="fy-models-draft"
            data-testid="opencode-draft-models"
            data-invalid={isErrorNotice(notices.draft) || undefined}
            aria-label="待保存的模型 ID"
          >
            <div className="fy-opencode-section-heading">
              <h3>待保存的模型 ID</h3>
              <Badge tone={draftModelIds.length > 0 ? "warning" : "neutral"}>
                待保存 · {draftModelIds.length}
              </Badge>
            </div>
            {currentFetchedModels?.truncated ? (
              <p className="fy-models-muted">已达到可显示的模型数量上限。</p>
            ) : null}
            {draftModelIds.length > 0 ? (
              <ModelSearchField
                id="opencode-draft-search"
                label="搜索待保存模型"
                value={draftSearch}
                onChange={setDraftSearch}
              />
            ) : null}
            <GroupedModelChips
              ids={filteredDraftIds}
              disableCollapse={Boolean(draftSearch.trim())}
              removable
              removeDisabled={busy !== null}
              ownedByById={ownedByById}
              onRemove={(modelId) => {
                setDraftModelIds((current) =>
                  current.filter((id) => id !== modelId),
                );
                clearPendingSaveWrite();
                draftCommit.markDirty();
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
                  searchId="opencode-probe-search"
                  modelIds={draftModelIds}
                  targetLabel="OpenCode"
                  protocolLabel="OpenAI Chat Completions"
                  ownedByById={ownedByById}
                  disabled={busy !== null && busy !== "reachability"}
                  resetVersion={draftCommit.resetVersion}
                  onPrepare={() => validateConnection(false)}
                  onBusyChange={(probing) =>
                    setBusy(probing ? "reachability" : null)
                  }
                  onStatus={(requestId) =>
                    ports.opencodeModels.getModelProbeStatus(requestId)
                  }
                  onCancel={(requestId) =>
                    ports.opencodeModels.cancelModelProbe(requestId)
                  }
                  onProbe={(modelId, requestId) =>
                    ports.opencodeModels.checkModel({
                      requestId,
                      app: "opencode",
                      baseUrl: baseUrl.trim(),
                      apiKey: apiKeyRef.current.trim(),
                      modelId,
                    })
                  }
                />
                <Button
                  disabled={busy !== null || loading || readFailed}
                  onClick={() => void fetchModels()}
                >
                  {busy === "fetch" ? "读取中…" : "拉取模型"}
                </Button>
                <Button
                  className="fy-control-button-danger"
                  disabled={busy !== null || draftModelIds.length === 0}
                  onClick={() => {
                    setDraftModelIds([]);
                    clearPendingSaveWrite();
                    draftCommit.markDirty();
                  }}
                >
                  清除所有模型
                </Button>
              </div>
              <FieldFeedback id="opencode-fetch-error" notice={notices.fetch} />
            </div>
            {currentFetchedModels && (
              <section aria-label="可添加的模型 ID">
                <div className="fy-opencode-section-heading">
                  <h3>选择要添加的模型</h3>
                  <Badge tone="accent">新拉取 · {candidateIds.length}</Badge>
                </div>
                {candidateIds.length > 0 && (
                  <ModelSearchField
                    id="opencode-fetched-search"
                    label="搜索可添加模型"
                    value={fetchedSearch}
                    onChange={setFetchedSearch}
                  />
                )}
                <GroupedModelChips
                  ids={filterModelIds(candidateIds, fetchedSearch)}
                  disableCollapse={Boolean(fetchedSearch.trim())}
                  selectedIds={draftModelIds}
                  selectDisabled={busy !== null}
                  ownedByById={ownedByById}
                  onSelect={(modelId) => {
                    setDraftModelIds((current) =>
                      current.includes(modelId)
                        ? current.filter((id) => id !== modelId)
                        : [...current, modelId],
                    );
                    clearPendingSaveWrite();
                    draftCommit.markDirty();
                    dismiss("draft");
                  }}
                  emptyLabel={
                    fetchedSearch.trim()
                      ? "没有匹配的模型 ID"
                      : "拉取到的模型均已保存。"
                  }
                />
              </section>
            )}
            <div className="fy-models-manual-row">
              <label className="fy-control-field fy-models-manual-field">
                自定义模型 ID
                <Input
                  ref={manualModelsInputRef}
                  id="opencode-manual-model-ids"
                  value={manualDraft}
                  onChange={(event) => {
                    setManualDraft(event.target.value);
                    clearPendingSaveWrite();
                    draftCommit.markDirty();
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
                    notices.draft ? "opencode-draft-error" : undefined
                  }
                />
              </label>
              <Button disabled={busy !== null} onClick={fillManualModels}>
                填入
              </Button>
            </div>
            <FieldFeedback id="opencode-draft-error" notice={notices.draft} />
          </section>
        </>
      )}

      <XaiSubscriptionSection
        key={subscriptionEpoch}
        active={active}
        app="opencode"
        collapsible
        defaultExpanded={false}
        expectedRevision={snapshotQuery.data?.revision ?? null}
        disabled={
          busy !== null ||
          loading ||
          readFailed ||
          writesBlocked ||
          pendingDeleteId !== null ||
          pendingProviderSelection !== null
        }
        writeTargets={writeTargets}
        onBeginWrite={beginSubscriptionWrite}
        onEndWrite={endSubscriptionWrite}
        onUnconfirmed={onBlockWrites}
      />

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
              disabled={busy === "delete" || pendingDeleteId === null}
              onClick={() => {
                if (pendingDeleteId) void deleteExistingModel(pendingDeleteId);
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
      <Dialog
        open={pendingProviderSelection !== null}
        originRef={providerSelectRef}
        onOpenChange={(open) => {
          if (!open) setPendingProviderSelection(null);
        }}
        title="切换供应商？"
        description="当前未保存的连接与模型设置将被清除。"
        actions={
          <>
            <Button onClick={() => setPendingProviderSelection(null)}>
              继续编辑
            </Button>
            <Button
              onClick={() => {
                if (pendingProviderSelection !== null)
                  applyProviderSelection(pendingProviderSelection);
              }}
            >
              放弃修改并切换
            </Button>
          </>
        }
      />
    </CatalogDetail>
  );
}
