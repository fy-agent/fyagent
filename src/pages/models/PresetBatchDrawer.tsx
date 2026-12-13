import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useMemo, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";

import {
  BATCH_CONFIGURABLE_TARGETS,
  DESKTOP_PRESET_TEMPLATES,
  buildBatchTargetSpecs,
  customGatewayToDesktopPreset,
  type CustomGatewayTemplate,
  type DesktopPresetTemplate,
  type SaveCustomGatewayTemplateRequest,
} from "../../domain/configuration/presets/desktopPresetTemplates";
import type { ApiProtocol } from "../../domain/configuration/providerApi";
import { getUndoEpochSnapshot } from "../../shared/features/change-snapshots-ui/invalidateAfterUndo";
import { ExternalLinkButton } from "../../shared/features/controls/ExternalLinkButton";
import { classifyBatchSetupCommandError } from "../../shared/features/models";
import { useFeatures } from "../../shared/features/provider";
import {
  featureKeys,
  markFirstUseGuideCompleted,
} from "../../shared/features/queries";
import type {
  BatchProviderPreviewItem,
  BatchSetupTargetId,
  BatchSetupTargetSpec,
  BatchTargetOutcome,
} from "../../shared/features/types";
import { isValidWriteMetadataValue } from "../../shared/features/write-receipts";
import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import {
  Badge,
  Checkbox,
  InlineNotice,
  Input,
  Spinner,
} from "../../shared/ui/primitives";
import {
  buildBatchSetupWriteRequest,
  describeBatchCommandError,
  describeBatchTargetOutcome,
  mergeBatchOutcomes,
  reconcileBatchOutcomes,
  type BatchCommandErrorView,
  type BlockedModelTargetId,
  type BlockedWriteMap,
  type BlockedWriteRecord,
} from "./writeReceipts";
import {
  reconcileBlockedTargets,
  type TargetReconciliationResult,
} from "./writeReconcile";
import {
  OFFICIAL_ONLY_DIRECTORY_TARGETS,
  officialOnlyReasonCopy,
  officialOnlySoftwareDestination,
} from "./SourceSetupDialog";

const TARGET_LABEL_MAP: Readonly<Record<BatchSetupTargetId, string>> =
  Object.fromEntries(
    BATCH_CONFIGURABLE_TARGETS.map((item) => [item.id, item.label]),
  ) as Record<BatchSetupTargetId, string>;

interface TemplateFormState {
  id?: string;
  name: string;
  summary: string;
  baseUrl: string;
  anthropicBaseUrl: string;
  defaultModelId: string;
  codexProtocol: ApiProtocol;
  apiKeyUrl: string;
}

function emptyTemplateForm(
  seed?: Partial<SaveCustomGatewayTemplateRequest> | null,
): TemplateFormState {
  return {
    id: seed?.id,
    name: seed?.name ?? "",
    summary: seed?.summary ?? "",
    baseUrl: seed?.baseUrl ?? "",
    anthropicBaseUrl: seed?.anthropicBaseUrl ?? "",
    defaultModelId: seed?.defaultModelId ?? "",
    codexProtocol: seed?.codexProtocol === "chat" ? "chat" : "responses",
    apiKeyUrl: seed?.apiKeyUrl ?? "",
  };
}

interface BoundBatchPreview {
  readonly previewId: string;
  readonly draftSignature: string;
  readonly targets: readonly BatchSetupTargetId[];
  readonly specs: readonly BatchSetupTargetSpec[];
  readonly items: readonly BatchProviderPreviewItem[];
  readonly hasUnready: boolean;
}

function validatePreviewMatchesTargets(
  requestedTargets: readonly BatchSetupTargetId[],
  items: readonly BatchProviderPreviewItem[],
): boolean {
  if (items.length === 0 || items.length !== requestedTargets.length) {
    return false;
  }
  const seen = new Set<BatchSetupTargetId>();
  for (let index = 0; index < requestedTargets.length; index += 1) {
    const item = items[index];
    const expected = requestedTargets[index];
    if (!item || item.target !== expected || seen.has(item.target)) {
      return false;
    }
    seen.add(item.target);
  }
  return true;
}

export function PresetBatchDrawer({
  open,
  originRef,
  onOpenChange,
  initialTemplateDraft,
  initialOpenTemplateEditor = false,
  sourceEntryHint,
  blockedTargets,
  onBlockTargets,
  onRecoverTargets,
}: {
  open: boolean;
  originRef?: DialogOriginRef;
  onOpenChange: (open: boolean) => void;
  initialTemplateDraft?: Partial<SaveCustomGatewayTemplateRequest> | null;
  initialOpenTemplateEditor?: boolean;
  sourceEntryHint?: "api-key" | "gateway";
  blockedTargets?: BlockedWriteMap;
  onBlockTargets?: (records: readonly BlockedWriteRecord[]) => void;
  onRecoverTargets?: (targets: readonly BlockedModelTargetId[]) => void;
}) {
  const navigate = useNavigate();
  const { ports } = useFeatures();
  const queryClient = useQueryClient();

  const customTemplatesQuery = useQuery({
    queryKey: featureKeys.customGatewayTemplates,
    queryFn: () => ports.providers.listCustomGatewayTemplates(),
    enabled: open,
  });

  const [selectedPresetId, setSelectedPresetId] = useState<string>(
    DESKTOP_PRESET_TEMPLATES[0].id,
  );
  const [apiKey, setApiKey] = useState("");
  const [apiKeyRevision, setApiKeyRevision] = useState(0);
  const [checkedTargets, setCheckedTargets] = useState<BatchSetupTargetId[]>(
    () =>
      BATCH_CONFIGURABLE_TARGETS.filter((t) => t.defaultChecked).map(
        (t) => t.id,
      ),
  );
  const [previewState, setPreviewState] = useState<BoundBatchPreview | null>(
    null,
  );
  const [outcomes, setOutcomes] = useState<BatchTargetOutcome[] | null>(null);
  const [localBlockedTargets, setLocalBlockedTargets] =
    useState<BlockedWriteMap>({});
  const [recheckResults, setRecheckResults] = useState<
    TargetReconciliationResult[] | null
  >(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [commandError, setCommandError] =
    useState<BatchCommandErrorView | null>(null);
  const writeLockRef = useRef(false);
  const previewRequestGenRef = useRef(0);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const effectiveBlockedTargets = useMemo<BlockedWriteMap>(
    () => ({
      ...localBlockedTargets,
      ...(blockedTargets ?? {}),
    }),
    [localBlockedTargets, blockedTargets],
  );
  const blockedRecordList = useMemo(
    () =>
      Object.values(effectiveBlockedTargets).filter(
        (item): item is BlockedWriteRecord => Boolean(item),
      ),
    [effectiveBlockedTargets],
  );
  const hasBlockedTargets = blockedRecordList.length > 0;

  // Custom template editor state
  const [templateForm, setTemplateForm] = useState<TemplateFormState | null>(
    () =>
      initialTemplateDraft
        ? emptyTemplateForm(initialTemplateDraft)
        : initialOpenTemplateEditor
          ? emptyTemplateForm()
          : null,
  );
  const [templateSaving, setTemplateSaving] = useState(false);
  const [templateError, setTemplateError] = useState<string | null>(null);

  const customTemplates = useMemo(
    () => customTemplatesQuery.data ?? [],
    [customTemplatesQuery.data],
  );

  const customPresets = useMemo(
    () => customTemplates.map(customGatewayToDesktopPreset),
    [customTemplates],
  );

  const allPresets = useMemo(
    () => [...DESKTOP_PRESET_TEMPLATES, ...customPresets],
    [customPresets],
  );

  const selectedPreset: DesktopPresetTemplate = useMemo(
    () =>
      allPresets.find((p) => p.id === selectedPresetId) ??
      DESKTOP_PRESET_TEMPLATES[0],
    [allPresets, selectedPresetId],
  );

  const supportedTargetIds = useMemo(
    () =>
      BATCH_CONFIGURABLE_TARGETS.filter(
        (item) => selectedPreset.targets[item.id] !== undefined,
      ),
    [selectedPreset],
  );

  const effectiveTargets = useMemo(
    () =>
      checkedTargets.filter(
        (id) =>
          selectedPreset.targets[id] !== undefined &&
          !effectiveBlockedTargets[id],
      ),
    [checkedTargets, selectedPreset, effectiveBlockedTargets],
  );

  const draftSignature = `${selectedPreset.id}::${apiKeyRevision}::${effectiveTargets.join(",")}`;
  const activePreview =
    previewState && previewState.draftSignature === draftSignature
      ? previewState
      : null;

  const recordBlockedTargets = (records: readonly BlockedWriteRecord[]) => {
    if (records.length === 0) return;
    const epoch = getUndoEpochSnapshot();
    const enriched = records.map((record) => ({
      ...record,
      undoEpochAtBlock: record.undoEpochAtBlock ?? epoch,
    }));
    setLocalBlockedTargets((prev) => {
      const next: BlockedWriteMap = { ...prev };
      for (const item of enriched) {
        next[item.target] = item;
      }
      return next;
    });
    onBlockTargets?.(enriched);
  };

  const releaseBlockedTargets = (targets: readonly BlockedModelTargetId[]) => {
    if (targets.length === 0) return;
    setLocalBlockedTargets((prev) => {
      const next: BlockedWriteMap = { ...prev };
      for (const target of targets) {
        delete next[target];
      }
      return next;
    });
    onRecoverTargets?.(targets);
    setOutcomes((prev) =>
      prev ? prev.filter((item) => !targets.includes(item.target)) : prev,
    );
  };

  const invalidateDraftPreview = () => {
    previewRequestGenRef.current += 1;
    setPreviewState(null);
    setError(null);
    setCommandError(null);
    // Preserve unresolved/blocked outcomes even when the user edits key, preset, or checkboxes
    setOutcomes((prev) => {
      if (!prev) return null;
      const unresolved = prev.filter(
        (item) => describeBatchTargetOutcome(item).blocksRetry,
      );
      return unresolved.length > 0 ? unresolved : null;
    });
  };

  const handleSelectPreset = (id: string) => {
    setSelectedPresetId(id);
    invalidateDraftPreview();
  };

  const toggleTarget = (id: BatchSetupTargetId, next: boolean) => {
    if (effectiveBlockedTargets[id]) return;
    invalidateDraftPreview();
    setCheckedTargets((prev) =>
      next
        ? prev.includes(id)
          ? prev
          : [...prev, id]
        : prev.filter((item) => item !== id),
    );
  };

  const handleSaveTemplate = async () => {
    if (!templateForm) return;
    setTemplateSaving(true);
    setTemplateError(null);
    try {
      const saved = await ports.providers.saveCustomGatewayTemplate({
        ...(templateForm.id ? { id: templateForm.id } : {}),
        name: templateForm.name,
        summary: templateForm.summary,
        baseUrl: templateForm.baseUrl,
        ...(templateForm.anthropicBaseUrl.trim()
          ? { anthropicBaseUrl: templateForm.anthropicBaseUrl.trim() }
          : {}),
        defaultModelId: templateForm.defaultModelId,
        codexProtocol: templateForm.codexProtocol,
        ...(templateForm.apiKeyUrl.trim()
          ? { apiKeyUrl: templateForm.apiKeyUrl.trim() }
          : {}),
      });
      await queryClient.invalidateQueries({
        queryKey: featureKeys.customGatewayTemplates,
      });
      setTemplateForm(null);
      handleSelectPreset(saved.id);
    } catch {
      setTemplateError("保存自定义模板失败，请检查填写内容后重试。");
    } finally {
      setTemplateSaving(false);
    }
  };

  const handleDeleteTemplate = async (template: CustomGatewayTemplate) => {
    setTemplateSaving(true);
    setTemplateError(null);
    try {
      await ports.providers.deleteCustomGatewayTemplate(template.id);
      await queryClient.invalidateQueries({
        queryKey: featureKeys.customGatewayTemplates,
      });
      if (selectedPresetId === template.id) {
        handleSelectPreset(DESKTOP_PRESET_TEMPLATES[0].id);
      }
    } catch {
      setTemplateError("删除自定义模板失败，请稍后重试。");
    } finally {
      setTemplateSaving(false);
    }
  };

  const handlePreview = async (
    overrideTargets?: readonly BatchSetupTargetId[],
  ) => {
    if (writeLockRef.current || busy) return;
    const effectiveKey =
      apiKey.trim() || selectedPreset.optionalDefaultApiKey || "";
    if (!effectiveKey) {
      setError("请先粘贴 API Key");
      return;
    }
    const reqTargets = (overrideTargets ?? effectiveTargets).filter(
      (id) =>
        selectedPreset.targets[id] !== undefined &&
        !effectiveBlockedTargets[id],
    );
    if (reqTargets.length === 0) {
      setError(
        hasBlockedTargets
          ? "当前已选应用存在待核对阻断，请先完成重新检查，或选择其他未受阻的应用。"
          : "请至少勾选 1 个要配置的应用",
      );
      return;
    }
    if (overrideTargets) {
      setCheckedTargets([...reqTargets]);
      // Keep only unresolved/blocked outcomes visible while displaying the fresh retry preview
      setOutcomes((prev) => {
        if (!prev) return null;
        const unresolved = prev.filter(
          (item) => describeBatchTargetOutcome(item).blocksRetry,
        );
        return unresolved.length > 0 ? unresolved : null;
      });
    }
    const reqGen = ++previewRequestGenRef.current;
    const reqSignature = `${selectedPreset.id}::${apiKeyRevision}::${reqTargets.join(",")}`;
    setBusy(true);
    setError(null);
    setCommandError(null);
    try {
      const specs = buildBatchTargetSpecs(selectedPreset, reqTargets);
      const result = await ports.providers.previewBatchSetup({
        targets: specs,
      });
      if (!mountedRef.current || previewRequestGenRef.current !== reqGen) {
        return;
      }
      if (!isValidWriteMetadataValue(result.previewId)) {
        setPreviewState(null);
        setError("预览标识缺失或无效，无法继续写入，请重新预览。");
        return;
      }
      if (!validatePreviewMatchesTargets(reqTargets, result.items)) {
        setPreviewState(null);
        setError("预览结果缺少部分所选目标，已拒绝继续写入，请重新预览。");
        return;
      }
      setPreviewState({
        previewId: result.previewId,
        draftSignature: reqSignature,
        targets: reqTargets,
        specs,
        items: result.items,
        hasUnready: result.items.some((item) => !item.ready),
      });
    } catch {
      if (!mountedRef.current || previewRequestGenRef.current !== reqGen) {
        return;
      }
      setPreviewState(null);
      setError("无法生成批量配置预览，请检查配置文件权限后重试。");
    } finally {
      if (mountedRef.current && previewRequestGenRef.current === reqGen) {
        setBusy(false);
      }
    }
  };

  const invalidateModelQueries = async () => {
    await Promise.all([
      queryClient.invalidateQueries({
        queryKey: featureKeys.modelHealthOverview,
      }),
      queryClient.invalidateQueries({ queryKey: featureKeys.workbuddyStatus }),
      queryClient.invalidateQueries({
        queryKey: featureKeys.workbuddyModelIds,
      }),
      queryClient.invalidateQueries({
        queryKey: featureKeys.openCodeModelSnapshot,
      }),
      queryClient.invalidateQueries({ queryKey: featureKeys.ompConfig }),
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
        queryKey: featureKeys.codexReloadStatus,
      }),
    ]);
  };

  const handleRecheck = async () => {
    if (writeLockRef.current || busy) return;
    const targetsToCheck = blockedRecordList.map((item) => item.target);
    if (targetsToCheck.length === 0) {
      await invalidateModelQueries();
      return;
    }
    setBusy(true);
    setError(null);
    setCommandError(null);
    try {
      const results = await reconcileBlockedTargets(
        ports,
        queryClient,
        targetsToCheck,
        effectiveBlockedTargets,
      );
      if (!mountedRef.current) return;
      setRecheckResults(results);
      const unlocked = results
        .filter((item) => item.ok)
        .map((item) => item.target);
      if (unlocked.length > 0) {
        releaseBlockedTargets(unlocked);
      }
      previewRequestGenRef.current += 1;
      setPreviewState(null);
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  };

  const handleConfirmDivergentTarget = (target: BlockedModelTargetId) => {
    releaseBlockedTargets([target]);
    setRecheckResults((prev) =>
      prev ? prev.filter((item) => item.target !== target) : null,
    );
  };

  const handleApply = async () => {
    if (writeLockRef.current || busy) return;
    const effectiveKey =
      apiKey.trim() || selectedPreset.optionalDefaultApiKey || "";
    if (!effectiveKey) {
      setError("请先粘贴 API Key");
      return;
    }
    if (!activePreview) {
      setError("配置已变更或尚未预览，请先点击“预览改动范围”。");
      return;
    }
    if (!isValidWriteMetadataValue(activePreview.previewId)) {
      setPreviewState(null);
      setError("预览标识缺失或无效，请重新预览。");
      return;
    }
    if (
      activePreview.targets.some((id) => Boolean(effectiveBlockedTargets[id]))
    ) {
      setPreviewState(null);
      setError("当前预览包含待核对阻断的应用，请先完成重新检查后重新预览。");
      return;
    }
    if (
      activePreview.hasUnready ||
      activePreview.items.some((item) => !item.ready)
    ) {
      setError("存在未就绪目标，请先解决预览中的提示或取消勾选后重新预览。");
      return;
    }
    if (
      !validatePreviewMatchesTargets(activePreview.targets, activePreview.items)
    ) {
      setPreviewState(null);
      setError("预览结果与所选目标不一致，已拒绝写入，请重新预览。");
      return;
    }

    const submittedPreview = activePreview;
    // Consume one-time native previewId immediately so it cannot be reused
    previewRequestGenRef.current += 1;
    setPreviewState(null);

    writeLockRef.current = true;
    setBusy(true);
    setError(null);
    setCommandError(null);

    const submittedTargets = [...submittedPreview.targets];
    try {
      const freshWrite = buildBatchSetupWriteRequest(
        submittedPreview.previewId,
      );
      const res = await ports.providers.applyBatchSetup(
        {
          apiKey: effectiveKey,
          targets: [...submittedPreview.specs],
        },
        freshWrite,
      );
      if (!mountedRef.current) return;

      const reconciled = reconcileBatchOutcomes(submittedTargets, res.outcomes);
      const merged = mergeBatchOutcomes(outcomes, reconciled);
      setOutcomes(merged);

      const reconciledViews = reconciled.map((item) => ({
        outcome: item,
        view: describeBatchTargetOutcome(item),
      }));
      const newlyBlocked: BlockedWriteRecord[] = reconciledViews
        .filter((entry) => entry.view.blocksRetry)
        .map((entry) => ({
          target: entry.outcome.target,
          outcome:
            entry.view.effectiveOutcome === "rollback_failed"
              ? "rollback_failed"
              : "unknown",
          ...(entry.outcome.receipt?.stage
            ? { stage: entry.outcome.receipt.stage }
            : {}),
          ...(entry.outcome.receipt?.reason
            ? { reason: entry.outcome.receipt.reason }
            : {}),
          ...(entry.outcome.receipt?.beforeRevision
            ? { beforeRevision: entry.outcome.receipt.beforeRevision }
            : {}),
          paths: entry.outcome.paths,
        }));
      if (newlyBlocked.length > 0) {
        recordBlockedTargets(newlyBlocked);
      }

      if (reconciledViews.some((entry) => entry.view.confirmed)) {
        markFirstUseGuideCompleted(queryClient, ports);
      }

      const mergedViews = merged.map(describeBatchTargetOutcome);
      const hasAnyUnresolvedAfterMerge =
        newlyBlocked.length > 0 ||
        hasBlockedTargets ||
        mergedViews.some((view) => !view.confirmed);
      const exactResponseComplete =
        res.outcomes.length === submittedTargets.length &&
        reconciledViews.every((entry) => entry.view.confirmed);

      if (exactResponseComplete && !hasAnyUnresolvedAfterMerge) {
        setApiKey("");
      }
      await invalidateModelQueries();
    } catch (err) {
      if (!mountedRef.current) return;
      const code = classifyBatchSetupCommandError(err);
      const view = describeBatchCommandError(code);
      setCommandError(view);
      if (view.blocksWrites) {
        recordBlockedTargets(
          submittedTargets.map((target) => ({
            target,
            outcome: "unknown",
            stage: "Readback",
            reason:
              code === "reconciliation_required"
                ? "reconciliation_required"
                : code === "worker_failed"
                  ? "worker_failed"
                  : "readback_failed",
          })),
        );
      }
    } finally {
      writeLockRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  };

  const outcomeEntries = useMemo(
    () =>
      outcomes?.map((outcome) => ({
        outcome,
        view: describeBatchTargetOutcome(outcome),
      })) ?? null,
    [outcomes],
  );

  const retryableFailedTargets =
    outcomeEntries
      ?.filter(
        (entry) =>
          entry.view.canRetry && !effectiveBlockedTargets[entry.outcome.target],
      )
      .map((entry) => entry.outcome.target) ?? [];

  const hasPreviewStaleOutcome = Boolean(
    outcomes?.some((item) => item.receipt?.reason === "preview_stale"),
  );

  const handleClose = () => {
    setApiKey("");
    invalidateDraftPreview();
    setTemplateForm(null);
    setTemplateError(null);
    onOpenChange(false);
  };

  const handleOpenOfficialOnlySoftware = (destination: string) => {
    if (busy) return;
    handleClose();
    navigate(destination);
  };

  const dialogDescription =
    sourceEntryHint === "gateway"
      ? "先新建或选择自定义网关模板，再粘贴 API Key 预览改动范围；确认写入前不会改动本地配置。"
      : sourceEntryHint === "api-key"
        ? "选择主流模型服务商并粘贴 API Key，先预览改动范围再按需写入；确认前不会改动本地配置。"
        : "选择服务商并粘贴 API Key，一次配好多个 AI 软件。";

  return (
    <Dialog
      open={open}
      size="comfortable"
      originRef={originRef}
      onOpenChange={(next) => {
        if (!next) {
          setApiKey("");
          invalidateDraftPreview();
          setTemplateForm(null);
          setTemplateError(null);
        }
        onOpenChange(next);
      }}
      title="一键配置主流大模型"
      description={dialogDescription}
      actions={
        <>
          <Button onClick={handleClose}>关闭</Button>
          {activePreview ? (
            <>
              <Button
                disabled={busy}
                onClick={() => {
                  previewRequestGenRef.current += 1;
                  setPreviewState(null);
                  setCommandError(null);
                }}
              >
                返回修改
              </Button>
              <Button
                className="fy-control-button-primary"
                disabled={busy || activePreview.hasUnready}
                onClick={() => void handleApply()}
              >
                {busy ? "正在写入…" : "确认一键写入"}
              </Button>
            </>
          ) : hasBlockedTargets && retryableFailedTargets.length === 0 ? (
            <Button
              className="fy-control-button-primary"
              disabled={busy}
              onClick={() => void handleRecheck()}
            >
              重新检查
            </Button>
          ) : outcomes && retryableFailedTargets.length > 0 ? (
            <>
              {hasBlockedTargets ? (
                <Button disabled={busy} onClick={() => void handleRecheck()}>
                  重新检查
                </Button>
              ) : null}
              <Button
                className="fy-control-button-primary"
                disabled={busy}
                onClick={() => void handlePreview(retryableFailedTargets)}
              >
                {hasPreviewStaleOutcome
                  ? `重新预览 (${retryableFailedTargets.length})`
                  : `重新预览失败项 (${retryableFailedTargets.length})`}
              </Button>
            </>
          ) : (
            <Button
              className="fy-control-button-primary"
              disabled={
                busy || templateForm !== null || effectiveTargets.length === 0
              }
              onClick={() => void handlePreview()}
            >
              {busy
                ? "正在检查…"
                : commandError?.canRetryFresh
                  ? "重新预览"
                  : "预览改动范围"}
            </Button>
          )}
        </>
      }
    >
      <div className="fy-preset-batch-body">
        <section aria-label="主流模型服务商">
          <div className="fy-preset-batch-step-header">
            <strong>1. 选择服务商或我的模板</strong>
            <div className="fy-preset-batch-header-tools">
              {selectedPreset.apiKeyUrl ? (
                <ExternalLinkButton url={selectedPreset.apiKeyUrl}>
                  前往获取 {selectedPreset.name} API Key
                </ExternalLinkButton>
              ) : null}
              <Button
                disabled={templateSaving}
                onClick={() => {
                  setTemplateError(null);
                  setTemplateForm((current) =>
                    current ? null : emptyTemplateForm(),
                  );
                }}
              >
                {templateForm ? "收起模板编辑" : "+ 新建自定义模板"}
              </Button>
            </div>
          </div>

          {templateForm ? (
            <div
              className="fy-custom-template-editor"
              aria-label="自定义网关模板表单"
            >
              <strong>
                {templateForm.id ? "编辑自定义网关模板" : "新建自定义网关模板"}
              </strong>
              <div className="fy-custom-template-fields">
                <label className="fy-models-field">
                  <span>模板名称</span>
                  <Input
                    value={templateForm.name}
                    onChange={(e) =>
                      setTemplateForm({ ...templateForm, name: e.target.value })
                    }
                    placeholder="例如 公司内部网关 / 我的中转站"
                  />
                </label>
                <label className="fy-models-field">
                  <span>默认模型 ID</span>
                  <Input
                    value={templateForm.defaultModelId}
                    onChange={(e) =>
                      setTemplateForm({
                        ...templateForm,
                        defaultModelId: e.target.value,
                      })
                    }
                    placeholder="例如 gpt-5.4 或 claude-sonnet-4-6"
                  />
                </label>
                <label className="fy-models-field">
                  <span>服务地址（OpenAI 兼容 Base URL）</span>
                  <Input
                    value={templateForm.baseUrl}
                    onChange={(e) =>
                      setTemplateForm({
                        ...templateForm,
                        baseUrl: e.target.value,
                      })
                    }
                    placeholder="https://gateway.example/v1"
                  />
                </label>
                <label className="fy-models-field">
                  <span>Claude 专用地址（选填，留空沿用上方地址）</span>
                  <Input
                    value={templateForm.anthropicBaseUrl}
                    onChange={(e) =>
                      setTemplateForm({
                        ...templateForm,
                        anthropicBaseUrl: e.target.value,
                      })
                    }
                    placeholder="https://gateway.example/anthropic"
                  />
                </label>
                <div className="fy-models-field">
                  <span>Codex 协议</span>
                  <div className="fy-models-chip-row">
                    {(["responses", "chat"] as const).map((proto) => (
                      <Button
                        key={proto}
                        className={
                          templateForm.codexProtocol === proto
                            ? "fy-control-button-primary"
                            : undefined
                        }
                        onClick={() =>
                          setTemplateForm({
                            ...templateForm,
                            codexProtocol: proto,
                          })
                        }
                      >
                        {proto === "responses"
                          ? "Responses API"
                          : "Chat Completions"}
                      </Button>
                    ))}
                  </div>
                </div>
                <label className="fy-models-field">
                  <span>备注说明（选填）</span>
                  <Input
                    value={templateForm.summary}
                    onChange={(e) =>
                      setTemplateForm({
                        ...templateForm,
                        summary: e.target.value,
                      })
                    }
                    placeholder="例如 团队共享中转网关"
                  />
                </label>
              </div>
              {templateError ? (
                <InlineNotice tone="error">{templateError}</InlineNotice>
              ) : null}
              <div className="fy-custom-template-actions">
                <Button
                  disabled={templateSaving}
                  onClick={() => {
                    setTemplateForm(null);
                    setTemplateError(null);
                  }}
                >
                  取消
                </Button>
                <Button
                  className="fy-control-button-primary"
                  disabled={templateSaving}
                  onClick={() => void handleSaveTemplate()}
                >
                  {templateSaving ? "正在保存…" : "保存模板"}
                </Button>
              </div>
            </div>
          ) : null}

          <div
            className="fy-preset-batch-grid"
            role="radiogroup"
            aria-label="选择模型服务商"
          >
            {DESKTOP_PRESET_TEMPLATES.map((preset) => {
              const active = preset.id === selectedPreset.id;
              return (
                <button
                  key={preset.id}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  className="fy-preset-batch-card"
                  data-selected={active ? "true" : undefined}
                  onClick={() => handleSelectPreset(preset.id)}
                >
                  <strong>{preset.name}</strong>
                  <span>{preset.summary}</span>
                </button>
              );
            })}
          </div>

          {customTemplates.length > 0 ? (
            <div className="fy-custom-template-section">
              <strong className="fy-custom-template-heading">
                我的自定义模板 ({customTemplates.length})
              </strong>
              <div
                className="fy-preset-batch-grid"
                role="radiogroup"
                aria-label="我的自定义网关模板"
              >
                {customTemplates.map((tpl) => {
                  const active = tpl.id === selectedPreset.id;
                  return (
                    <div
                      key={tpl.id}
                      className="fy-custom-template-card-wrap"
                      data-selected={active ? "true" : undefined}
                    >
                      <button
                        type="button"
                        role="radio"
                        aria-checked={active}
                        className="fy-custom-template-select"
                        onClick={() => handleSelectPreset(tpl.id)}
                      >
                        <strong>{tpl.name}</strong>
                        <span>
                          {tpl.defaultModelId} · {tpl.summary || tpl.baseUrl}
                        </span>
                      </button>
                      <div className="fy-custom-template-card-tools">
                        <Button
                          disabled={templateSaving}
                          aria-label={`编辑模板 ${tpl.name}`}
                          onClick={() => {
                            setTemplateError(null);
                            setTemplateForm(emptyTemplateForm(tpl));
                          }}
                        >
                          编辑
                        </Button>
                        <Button
                          disabled={templateSaving}
                          aria-label={`删除模板 ${tpl.name}`}
                          onClick={() => void handleDeleteTemplate(tpl)}
                        >
                          删除
                        </Button>
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          ) : null}
        </section>

        <section aria-label="填写 API Key 与目标软件">
          <label className="fy-models-field">
            <strong>
              {selectedPreset.optionalDefaultApiKey
                ? "2. API Key（本地模型可留空）"
                : "2. 粘贴 API Key"}
            </strong>
            <Input
              type="password"
              value={apiKey}
              onChange={(e) => {
                setApiKeyRevision((value) => value + 1);
                setApiKey(e.target.value);
                invalidateDraftPreview();
              }}
              placeholder={
                selectedPreset.optionalDefaultApiKey
                  ? `留空将使用本地占位符 ${selectedPreset.optionalDefaultApiKey}`
                  : `粘贴 ${selectedPreset.name} 的 API Key`
              }
              autoComplete="off"
            />
            {selectedPreset.optionalDefaultApiKey ? (
              <small className="fy-models-muted">
                本机 Ollama 默认无需真实 API Key，留空将使用本地占位符{" "}
                <code>{selectedPreset.optionalDefaultApiKey}</code>
                （如已启用鉴权代理可直接填写密钥）。
              </small>
            ) : null}
          </label>

          <div className="fy-preset-batch-targets">
            <strong>3. 勾选要同步写入的 AI 软件</strong>
            <div className="fy-preset-batch-target-list">
              {supportedTargetIds.map((item) => {
                const mapping = selectedPreset.targets[item.id]!;
                const blocked = Boolean(effectiveBlockedTargets[item.id]);
                return (
                  <label key={item.id} className="fy-preset-batch-target-row">
                    <Checkbox
                      checked={!blocked && effectiveTargets.includes(item.id)}
                      disabled={blocked || busy}
                      onCheckedChange={(next) => toggleTarget(item.id, next)}
                      label={item.label}
                    />
                    <span className="fy-preset-batch-target-name">
                      {item.label}
                    </span>
                    {blocked ? (
                      <Badge tone="warning">
                        {effectiveBlockedTargets[item.id]?.outcome ===
                        "rollback_failed"
                          ? "恢复失败，已暂停写入"
                          : "结果待确认，已暂停写入"}
                      </Badge>
                    ) : null}
                    <code className="fy-preset-batch-target-meta">
                      {mapping.modelId} · {mapping.protocol}
                    </code>
                  </label>
                );
              })}
            </div>
            {OFFICIAL_ONLY_DIRECTORY_TARGETS.length > 0 ? (
              <section
                className="fy-preset-batch-filtered"
                aria-label="已按目录过滤的官方独享软件"
              >
                <span className="fy-preset-batch-filtered-heading">
                  已按目录过滤（不支持自定义模型批量写入）
                </span>
                <ul className="fy-preset-batch-filtered-list">
                  {OFFICIAL_ONLY_DIRECTORY_TARGETS.map((entry) => (
                    <li
                      key={entry.agentId}
                      className="fy-preset-batch-filtered-row"
                    >
                      <div className="fy-preset-batch-filtered-copy">
                        <div className="fy-preset-batch-filtered-title">
                          <strong>{entry.displayName}</strong>
                          <Badge tone="neutral">仅支持官方模型</Badge>
                        </div>
                        <span>{officialOnlyReasonCopy(entry)}</span>
                      </div>
                      <Button
                        disabled={busy}
                        aria-label={`前往软件页：${entry.displayName}`}
                        onClick={() =>
                          handleOpenOfficialOnlySoftware(
                            officialOnlySoftwareDestination(entry),
                          )
                        }
                      >
                        前往软件页
                      </Button>
                    </li>
                  ))}
                </ul>
              </section>
            ) : null}
          </div>
        </section>

        {busy ? (
          <div className="fy-models-loading">
            <Spinner label="正在处理批量配置" />
            <span>正在处理所选应用的配置…</span>
          </div>
        ) : null}

        {hasBlockedTargets ? (
          <InlineNotice tone="error">
            <div>
              <strong>以下应用状态待确认或恢复未完成，已暂停写入：</strong>
              <ul>
                {blockedRecordList.map((record) => {
                  const recheck = recheckResults?.find(
                    (item) => item.target === record.target,
                  );
                  return (
                    <li key={record.target}>
                      <strong>{TARGET_LABEL_MAP[record.target]}</strong> ·{" "}
                      {record.outcome === "rollback_failed"
                        ? "恢复失败"
                        : "结果待确认"}
                      {record.paths && record.paths.length > 0
                        ? ` · 文件：${record.paths.join(" , ")}`
                        : ""}
                      {recheck && !recheck.ok ? ` · ${recheck.message}` : ""}
                      {recheck?.requiresExplicitConfirm ? (
                        <Button
                          disabled={busy}
                          onClick={() =>
                            handleConfirmDivergentTarget(record.target)
                          }
                        >
                          已核对 {TARGET_LABEL_MAP[record.target]}，解除限制
                        </Button>
                      ) : null}
                    </li>
                  );
                })}
              </ul>
            </div>
          </InlineNotice>
        ) : null}

        {error ? <InlineNotice tone="error">{error}</InlineNotice> : null}
        {commandError ? (
          <InlineNotice tone={commandError.tone}>
            {commandError.message}
          </InlineNotice>
        ) : null}

        {activePreview ? (
          <section
            className="fy-preset-batch-preview"
            aria-label="即将改动的配置文件预览"
          >
            <strong>即将改动的配置文件</strong>
            <p className="fy-preset-batch-paths">
              仅更新所选软件的模型地址、密钥与模型
              ID，写入前自动备份；绝不改动聊天记录、MCP、Skills、官方订阅登录及其他手改字段。
            </p>
            {activePreview.hasUnready ? (
              <InlineNotice tone="warning">
                存在未就绪目标，请先处理下方提示或取消勾选未就绪应用后再重新预览。
              </InlineNotice>
            ) : null}
            <ul>
              {activePreview.items.map((item) => (
                <li key={item.target}>
                  <div>
                    <strong>{TARGET_LABEL_MAP[item.target]}</strong> · 模型{" "}
                    <code>{item.modelId}</code> · 地址{" "}
                    <code>{item.baseUrl}</code>
                  </div>
                  {item.paths.length > 0 ? (
                    <div className="fy-preset-batch-paths">
                      文件：{item.paths.join(" , ")}
                    </div>
                  ) : null}
                  {item.warning ? (
                    <InlineNotice tone="warning">{item.warning}</InlineNotice>
                  ) : null}
                </li>
              ))}
            </ul>
          </section>
        ) : null}

        {outcomeEntries ? (
          <section
            className="fy-preset-batch-outcomes"
            aria-label="批量写入结果"
          >
            <strong>执行结果</strong>
            <ul>
              {outcomeEntries.map(({ outcome, view }) => (
                <li
                  key={outcome.target}
                  className="fy-preset-batch-outcome-row"
                >
                  <Badge tone={view.badgeTone}>{view.badgeLabel}</Badge>
                  <strong>{TARGET_LABEL_MAP[outcome.target]}</strong>
                  <span>
                    {view.summary}
                    {view.blocksRetry && outcome.paths.length > 0
                      ? `（受影响文件：${outcome.paths.join(" , ")}）`
                      : ""}
                  </span>
                </li>
              ))}
            </ul>
          </section>
        ) : null}
      </div>
    </Dialog>
  );
}
