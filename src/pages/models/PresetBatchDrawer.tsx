import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";

import {
  BATCH_CONFIGURABLE_TARGETS,
  BATCH_SETUP_TARGET_IDS,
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
import {
  classifyBatchSetupCommandError,
  describeHeaderProjection,
  hasBlockingHeaderProjection,
  isValidBatchPreviewId,
} from "../../shared/features/models";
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
import {
  sanitizeDisplayWarning,
  sanitizeUrlForDisplay,
} from "./cloneFieldPlan";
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
  BATCH_TARGET_AGENT_ID,
  OFFICIAL_ONLY_DIRECTORY_TARGETS,
  evaluateTargetInstallReadiness,
  officialOnlyReasonCopy,
  officialOnlySoftwareDestination,
  type TargetInstallReadinessView,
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
  readonly hasHeaderBlock: boolean;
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

function presetMappingSignature(preset: DesktopPresetTemplate | null) {
  if (!preset) return null;
  // Bind only the service identity and concrete destinations, never the key.
  return JSON.stringify([
    preset.id,
    preset.name,
    preset.apiKeyUrl,
    Boolean(preset.optionalDefaultApiKey),
    buildBatchTargetSpecs(preset, BATCH_SETUP_TARGET_IDS),
  ]);
}

function unresolvedOnly(outcomes: BatchTargetOutcome[] | null) {
  const unresolved = outcomes?.filter(
    (item) => describeBatchTargetOutcome(item).blocksRetry,
  );
  return unresolved?.length ? unresolved : null;
}

export function PresetBatchDrawer({
  open,
  originRef,
  onOpenChange,
  initialTemplateDraft,
  initialOpenTemplateEditor = false,
  sourceEntryHint,
  blockedTargets,
  initialUnresolvedOutcomes,
  onUnresolvedOutcomesChange,
  onApplyingChange,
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
  initialUnresolvedOutcomes?: readonly BatchTargetOutcome[];
  onUnresolvedOutcomesChange?: (
    outcomes: readonly BatchTargetOutcome[],
  ) => void;
  onApplyingChange?: (applying: boolean) => void;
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
    retry: false,
  });

  const readinessQueries = useQueries({
    queries: BATCH_CONFIGURABLE_TARGETS.map((item) => {
      const agentId = BATCH_TARGET_AGENT_ID[item.id];
      return {
        queryKey: featureKeys.agentInstallReadiness(agentId),
        queryFn: () => ports.agentInstallReadiness.get(agentId),
        enabled: open,
        retry: false,
      };
    }),
  });

  const readinessByTarget = useMemo(() => {
    const entries = BATCH_CONFIGURABLE_TARGETS.map((item, index) => {
      const query = readinessQueries[index];
      const agentId = BATCH_TARGET_AGENT_ID[item.id];
      return [
        item.id,
        evaluateTargetInstallReadiness(agentId, {
          isPending: query?.isPending ?? true,
          isError: query?.isError ?? false,
          data: query?.data,
        }),
      ] as const;
    });
    return Object.fromEntries(entries) as Record<
      BatchSetupTargetId,
      TargetInstallReadinessView
    >;
  }, [readinessQueries]);

  const [selectedPresetId, setSelectedPresetId] = useState<string | null>(
    DESKTOP_PRESET_TEMPLATES[0]?.id ?? null,
  );
  const [templateSelectionNotice, setTemplateSelectionNotice] = useState<
    string | null
  >(null);
  const [apiKey, setApiKey] = useState("");
  const [apiKeyRevision, setApiKeyRevision] = useState(0);
  // Never pre-check targets on open; users must explicitly choose confirmed installed targets.
  const [checkedTargets, setCheckedTargets] = useState<BatchSetupTargetId[]>(
    [],
  );
  const [previewState, setPreviewState] = useState<BoundBatchPreview | null>(
    null,
  );
  const [outcomes, setOutcomes] = useState<BatchTargetOutcome[] | null>(() => {
    const preserved = initialUnresolvedOutcomes?.filter(
      (item) => describeBatchTargetOutcome(item).blocksRetry,
    );
    return preserved && preserved.length > 0 ? preserved : null;
  });
  const outcomesRef = useRef<BatchTargetOutcome[] | null>(outcomes);
  const [localBlockedTargets, setLocalBlockedTargets] =
    useState<BlockedWriteMap>({});
  const [recheckResults, setRecheckResults] = useState<
    TargetReconciliationResult[] | null
  >(null);
  const [previewBusy, setPreviewBusy] = useState(false);
  const [recheckBusy, setRecheckBusy] = useState(false);
  const [applying, setApplying] = useState(false);
  const busy = previewBusy || recheckBusy || applying;
  const [error, setError] = useState<string | null>(null);
  const [commandError, setCommandError] =
    useState<BatchCommandErrorView | null>(null);
  const writeLockRef = useRef(false);
  const previewRequestGenRef = useRef(0);
  const activePreviewGenRef = useRef<number | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    outcomesRef.current = outcomes;
  }, [outcomes]);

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
  const templateDrafts = useRef(
    new Map<string | undefined, TemplateFormState>(),
  );
  const [templateSaving, setTemplateSaving] = useState(false);
  const writing = applying || templateSaving;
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

  const isSelectedBuiltIn =
    selectedPresetId !== null &&
    DESKTOP_PRESET_TEMPLATES.some((p) => p.id === selectedPresetId);

  const selectedPreset: DesktopPresetTemplate | null = useMemo(
    () =>
      selectedPresetId !== null
        ? (allPresets.find((p) => p.id === selectedPresetId) ?? null)
        : null,
    [allPresets, selectedPresetId],
  );

  const selectedPresetMissingOrErrored =
    selectedPresetId !== null &&
    !isSelectedBuiltIn &&
    !customTemplatesQuery.isPending &&
    (customTemplatesQuery.isError || selectedPreset === null);

  const selectedPresetAvailable =
    selectedPreset !== null &&
    (isSelectedBuiltIn ||
      (!customTemplatesQuery.isError &&
        !customTemplatesQuery.isPending &&
        !customTemplatesQuery.isFetching));

  const presetBinding = selectedPresetMissingOrErrored
    ? null
    : presetMappingSignature(selectedPreset);
  const [previousBinding, setPreviousBinding] = useState(presetBinding);
  if (previousBinding !== presetBinding) {
    setPreviousBinding(presetBinding);
    setApiKey("");
    setApiKeyRevision((value) => value + 1);
    setCheckedTargets([]);
    setPreviewBusy(false);
    setPreviewState(null);
    setOutcomes(unresolvedOnly);
    setError(null);
    setCommandError(null);
  }
  const currentRevision = useRef(apiKeyRevision);
  useLayoutEffect(() => {
    currentRevision.current = apiKeyRevision;
  }, [apiKeyRevision]);

  useEffect(() => {
    if (selectedPresetMissingOrErrored) {
      previewRequestGenRef.current += 1;
      activePreviewGenRef.current = null;
    }
  }, [selectedPresetMissingOrErrored]);

  const supportedTargetIds = useMemo(
    () =>
      selectedPreset
        ? BATCH_CONFIGURABLE_TARGETS.filter(
            (item) => selectedPreset.targets[item.id] !== undefined,
          )
        : [],
    [selectedPreset],
  );

  const anySupportedTargetChecking = supportedTargetIds.some(
    (item) => readinessByTarget[item.id].status === "checking",
  );
  const eligibleSupportedTargetCount = supportedTargetIds.filter(
    (item) =>
      readinessByTarget[item.id].eligible && !effectiveBlockedTargets[item.id],
  ).length;

  const effectiveTargets = useMemo(
    () =>
      selectedPreset && selectedPresetAvailable
        ? checkedTargets.filter(
            (id) =>
              selectedPreset.targets[id] !== undefined &&
              !effectiveBlockedTargets[id] &&
              readinessByTarget[id].eligible,
          )
        : [],
    [
      checkedTargets,
      selectedPreset,
      selectedPresetAvailable,
      effectiveBlockedTargets,
      readinessByTarget,
    ],
  );

  // Readiness can change independently of the disabled controls. A later
  // reinstall must not revive a previous selection or its preview ticket.
  const installedSelections = checkedTargets.filter(
    (id) => readinessByTarget[id].eligible,
  );
  if (installedSelections.length !== checkedTargets.length) {
    setCheckedTargets(installedSelections);
    setApiKeyRevision((value) => value + 1);
    setPreviewBusy(false);
    setPreviewState(null);
  }

  const signatureFor = (targets: readonly BatchSetupTargetId[]) =>
    JSON.stringify([presetBinding, apiKeyRevision, targets]);
  const draftSignature = signatureFor(effectiveTargets);
  const activePreview =
    selectedPresetAvailable &&
    previewState &&
    previewState.draftSignature === draftSignature
      ? previewState
      : null;

  const recordBlockedTargets = (records: readonly BlockedWriteRecord[]) => {
    if (records.length === 0) return;
    const epoch = getUndoEpochSnapshot();
    const enriched = records.map((record) => ({
      ...record,
      undoEpochAtBlock: record.undoEpochAtBlock ?? epoch,
    }));
    onBlockTargets?.(enriched);
    if (mountedRef.current) {
      setLocalBlockedTargets((prev) => {
        const next: BlockedWriteMap = { ...prev };
        for (const item of enriched) {
          next[item.target] = item;
        }
        return next;
      });
    }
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
    const prevOutcomes = outcomesRef.current;
    const nextOutcomes = prevOutcomes
      ? prevOutcomes.filter((item) => !targets.includes(item.target))
      : null;
    const nextUnresolved = nextOutcomes
      ? nextOutcomes.filter(
          (item) => describeBatchTargetOutcome(item).blocksRetry,
        )
      : [];
    setOutcomes(nextOutcomes && nextOutcomes.length > 0 ? nextOutcomes : null);
    onUnresolvedOutcomesChange?.(nextUnresolved);
  };

  const invalidateDraftPreview = () => {
    previewRequestGenRef.current += 1;
    activePreviewGenRef.current = null;
    setPreviewBusy(false);
    setPreviewState(null);
    setError(null);
    setCommandError(null);
    // Preserve unresolved/blocked outcomes even when the user edits key, preset, or checkboxes
    setOutcomes(unresolvedOnly);
  };

  const handleSelectPreset = (id: string) => {
    if (writeLockRef.current || busy || writing || id === selectedPresetId)
      return;
    setSelectedPresetId(id);
    setTemplateSelectionNotice(null);
    invalidateDraftPreview();
  };

  const toggleTarget = (id: BatchSetupTargetId, next: boolean) => {
    if (
      writeLockRef.current ||
      busy ||
      applying ||
      effectiveBlockedTargets[id] ||
      !readinessByTarget[id].eligible
    ) {
      return;
    }
    invalidateDraftPreview();
    setCheckedTargets((prev) =>
      next
        ? prev.includes(id)
          ? prev
          : [...prev, id]
        : prev.filter((item) => item !== id),
    );
  };

  const switchTemplateForm = (next: TemplateFormState | null) => {
    if (writeLockRef.current || busy) return;
    if (templateForm) templateDrafts.current.set(templateForm.id, templateForm);
    setTemplateError(null);
    setTemplateForm(
      next ? (templateDrafts.current.get(next.id) ?? next) : null,
    );
  };

  const discardTemplateForm = () => {
    templateDrafts.current.delete(templateForm?.id);
    setTemplateForm(null);
    setTemplateError(null);
  };

  const setTemplatePending = (pending: boolean) => {
    writeLockRef.current = pending;
    onApplyingChange?.(pending);
    if (mountedRef.current) setTemplateSaving(pending);
  };

  const handleSaveTemplate = async () => {
    if (!templateForm || writeLockRef.current || busy || applying) return;
    setTemplatePending(true);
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
      queryClient.setQueryData<CustomGatewayTemplate[]>(
        featureKeys.customGatewayTemplates,
        (prev) => {
          const list = prev ?? [];
          return list.some((item) => item.id === saved.id)
            ? list.map((item) => (item.id === saved.id ? saved : item))
            : [...list, saved];
        },
      );
      await queryClient.invalidateQueries({
        queryKey: featureKeys.customGatewayTemplates,
      });
      if (!mountedRef.current) return;
      discardTemplateForm();
      setSelectedPresetId(saved.id);
      setTemplateSelectionNotice(null);
    } catch {
      if (mountedRef.current)
        setTemplateError("保存自定义模板失败，请检查填写内容后重试。");
    } finally {
      setTemplatePending(false);
    }
  };

  const handleDeleteTemplate = async (template: CustomGatewayTemplate) => {
    if (writeLockRef.current || busy || applying) return;
    setTemplatePending(true);
    setTemplateError(null);
    try {
      await ports.providers.deleteCustomGatewayTemplate(template.id);
      await queryClient.invalidateQueries({
        queryKey: featureKeys.customGatewayTemplates,
      });
      if (!mountedRef.current) return;
      templateDrafts.current.delete(template.id);
      if (templateForm?.id === template.id) discardTemplateForm();
      if (selectedPresetId === template.id) {
        setSelectedPresetId(null);
        setTemplateSelectionNotice(
          "已删除原选中的自定义模板，已清空此前输入的 API Key 与预览；请重新选择服务商或模板。",
        );
        invalidateDraftPreview();
      }
    } catch {
      if (mountedRef.current)
        setTemplateError("删除自定义模板失败，请稍后重试。");
    } finally {
      setTemplatePending(false);
    }
  };

  const handlePreview = async (
    overrideTargets?: readonly BatchSetupTargetId[],
  ) => {
    if (writeLockRef.current || busy || applying) return;
    if (!selectedPreset || !selectedPresetAvailable) {
      setError("当前服务商或自定义模板不可用，请重新选择后再预览。");
      return;
    }
    const effectiveKey =
      apiKey.trim() || selectedPreset.optionalDefaultApiKey || "";
    if (!effectiveKey) {
      setError("请先粘贴 API Key");
      return;
    }
    const reqTargets = (overrideTargets ?? effectiveTargets).filter(
      (id) =>
        selectedPreset.targets[id] !== undefined &&
        !effectiveBlockedTargets[id] &&
        readinessByTarget[id].eligible,
    );
    if (reqTargets.length === 0) {
      setError(
        hasBlockedTargets
          ? "当前已选应用存在待核对阻断，请先完成重新检查，或选择其他已安装且未受阻的应用。"
          : "请至少勾选 1 个已确认安装且可配置的应用",
      );
      return;
    }
    if (overrideTargets) {
      setCheckedTargets([...reqTargets]);
      // Keep only unresolved/blocked outcomes visible while displaying the fresh retry preview
      setOutcomes(unresolvedOnly);
    }
    const reqGen = ++previewRequestGenRef.current;
    const reqSignature = signatureFor(reqTargets);
    const isCurrent = () =>
      mountedRef.current &&
      previewRequestGenRef.current === reqGen &&
      currentRevision.current === apiKeyRevision;
    activePreviewGenRef.current = reqGen;
    setPreviewBusy(true);
    setError(null);
    setCommandError(null);
    try {
      const specs = buildBatchTargetSpecs(selectedPreset, reqTargets);
      const result = await ports.providers.previewBatchSetup({
        targets: specs,
      });
      if (!isCurrent()) return;
      if (!isValidBatchPreviewId(result.previewId)) {
        setPreviewState(null);
        setError("预览标识缺失或无效，无法继续写入，请重新预览。");
        return;
      }
      if (!validatePreviewMatchesTargets(reqTargets, result.items)) {
        setPreviewState(null);
        setError("预览结果缺少部分所选目标，已拒绝继续写入，请重新预览。");
        return;
      }
      const hasHeaderBlock = result.items.some((item) =>
        hasBlockingHeaderProjection(item.headers),
      );
      setPreviewState({
        previewId: result.previewId,
        draftSignature: reqSignature,
        targets: reqTargets,
        specs,
        items: result.items,
        hasUnready: hasHeaderBlock || result.items.some((item) => !item.ready),
        hasHeaderBlock,
      });
    } catch {
      if (!isCurrent()) return;
      setPreviewState(null);
      setError("无法生成批量配置预览，请检查配置文件权限后重试。");
    } finally {
      if (mountedRef.current && activePreviewGenRef.current === reqGen) {
        activePreviewGenRef.current = null;
        setPreviewBusy(false);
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
    setRecheckBusy(true);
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
      activePreviewGenRef.current = null;
      setPreviewBusy(false);
      setPreviewState(null);
    } finally {
      if (mountedRef.current) setRecheckBusy(false);
    }
  };

  const handleConfirmDivergentTarget = (target: BlockedModelTargetId) => {
    releaseBlockedTargets([target]);
    setRecheckResults((prev) =>
      prev ? prev.filter((item) => item.target !== target) : null,
    );
  };

  const handleApply = async () => {
    if (writeLockRef.current || busy || applying) return;
    if (!selectedPreset || !selectedPresetAvailable) {
      setPreviewState(null);
      setError(
        "当前服务商或自定义模板不可用，已禁止写入，请重新选择后再预览。",
      );
      return;
    }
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
    if (!isValidBatchPreviewId(activePreview.previewId)) {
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
      activePreview.targets.some(
        (id) =>
          selectedPreset.targets[id] === undefined ||
          !readinessByTarget[id].eligible,
      )
    ) {
      setPreviewState(null);
      setError("当前预览包含未确认安装或不支持该模板的应用，请重新预览。");
      return;
    }
    if (
      activePreview.hasHeaderBlock ||
      activePreview.items.some((item) =>
        hasBlockingHeaderProjection(item.headers),
      )
    ) {
      setError(
        "所选目标存在需单独核对的自定义请求头，已禁止直接写入，请取消勾选受影响应用或前往单端模型设置单独核对。",
      );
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
    activePreviewGenRef.current = null;
    setPreviewBusy(false);
    setPreviewState(null);

    writeLockRef.current = true;
    setApplying(true);
    onApplyingChange?.(true);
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

      // Reconcile and propagate unresolved blocks to parent BEFORE checking mountedRef
      // so delayed unknown/rollback_failed outcomes are never dropped if unmounted.
      const reconciled = reconcileBatchOutcomes(submittedTargets, res.outcomes);
      const merged = mergeBatchOutcomes(outcomesRef.current, reconciled);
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

      const unresolvedAfterMerge = merged.filter(
        (item) => describeBatchTargetOutcome(item).blocksRetry,
      );
      onUnresolvedOutcomesChange?.(unresolvedAfterMerge);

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

      if (mountedRef.current) {
        if (currentRevision.current !== apiKeyRevision) {
          setOutcomes(unresolvedOnly(merged));
        } else {
          setOutcomes(merged);
          if (exactResponseComplete && !hasAnyUnresolvedAfterMerge) {
            setApiKey("");
          }
        }
      }
      await invalidateModelQueries();
    } catch (err) {
      const code = classifyBatchSetupCommandError(err);
      const view = describeBatchCommandError(code);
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
      if (!mountedRef.current || currentRevision.current !== apiKeyRevision)
        return;
      setCommandError(view);
    } finally {
      writeLockRef.current = false;
      onApplyingChange?.(false);
      if (mountedRef.current) {
        setApplying(false);
      }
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
          entry.view.canRetry &&
          !effectiveBlockedTargets[entry.outcome.target] &&
          selectedPreset !== null &&
          selectedPresetAvailable &&
          selectedPreset.targets[entry.outcome.target] !== undefined &&
          readinessByTarget[entry.outcome.target].eligible,
      )
      .map((entry) => entry.outcome.target) ?? [];

  const hasPreviewStaleOutcome = Boolean(
    outcomes?.some((item) => item.receipt?.reason === "preview_stale"),
  );

  const handleClose = () => {
    if (writeLockRef.current || writing) return;
    setApiKey("");
    setCheckedTargets([]);
    templateDrafts.current.clear();
    setApiKeyRevision((value) => value + 1);
    invalidateDraftPreview();
    setTemplateForm(null);
    setTemplateError(null);
    onOpenChange(false);
  };

  const handleOpenOfficialOnlySoftware = (destination: string) => {
    if (writeLockRef.current || busy || applying) return;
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
      dismissible={!writing}
      onOpenChange={(next) => (next ? onOpenChange(true) : handleClose())}
      title="一键配置主流大模型"
      description={dialogDescription}
      actions={
        <>
          <Button disabled={writing} onClick={handleClose}>
            关闭
          </Button>
          {!activePreview && hasBlockedTargets ? (
            <Button
              disabled={busy || writing}
              onClick={() => void handleRecheck()}
            >
              重新检查
            </Button>
          ) : null}
          {activePreview ? (
            <>
              <Button
                disabled={busy || writing}
                onClick={() => {
                  previewRequestGenRef.current += 1;
                  activePreviewGenRef.current = null;
                  setPreviewBusy(false);
                  setPreviewState(null);
                  setCommandError(null);
                }}
              >
                返回修改
              </Button>
              <Button
                className="fy-control-button-primary"
                disabled={
                  busy ||
                  writing ||
                  templateForm !== null ||
                  activePreview.hasUnready ||
                  activePreview.hasHeaderBlock ||
                  !selectedPresetAvailable
                }
                onClick={() => void handleApply()}
              >
                {applying ? "正在写入…" : "确认一键写入"}
              </Button>
            </>
          ) : outcomes && retryableFailedTargets.length > 0 ? (
            <Button
              className="fy-control-button-primary"
              disabled={
                busy ||
                writing ||
                templateForm !== null ||
                !selectedPresetAvailable
              }
              onClick={() => void handlePreview(retryableFailedTargets)}
            >
              {hasPreviewStaleOutcome
                ? `重新预览 (${retryableFailedTargets.length})`
                : `重新预览失败项 (${retryableFailedTargets.length})`}
            </Button>
          ) : !hasBlockedTargets || effectiveTargets.length > 0 ? (
            <Button
              className="fy-control-button-primary"
              disabled={
                busy ||
                writing ||
                templateForm !== null ||
                !selectedPresetAvailable ||
                effectiveTargets.length === 0
              }
              onClick={() => void handlePreview()}
            >
              {busy
                ? "正在检查…"
                : commandError?.canRetryFresh
                  ? "重新预览"
                  : "预览改动范围"}
            </Button>
          ) : null}
        </>
      }
    >
      <div className="fy-preset-batch-body">
        <section aria-label="主流模型服务商">
          <div className="fy-preset-batch-step-header">
            <strong>1. 选择服务商或我的模板</strong>
            <div className="fy-preset-batch-header-tools">
              {selectedPreset &&
              selectedPresetAvailable &&
              selectedPreset.apiKeyUrl ? (
                <ExternalLinkButton url={selectedPreset.apiKeyUrl}>
                  前往获取 {selectedPreset.name} API Key
                </ExternalLinkButton>
              ) : null}
              <Button
                disabled={busy || writing}
                onClick={() =>
                  switchTemplateForm(templateForm ? null : emptyTemplateForm())
                }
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
                    disabled={writing}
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
                    disabled={writing}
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
                    disabled={writing}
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
                    disabled={writing}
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
                        disabled={writing}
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
                    disabled={writing}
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
                <Button disabled={writing} onClick={discardTemplateForm}>
                  取消
                </Button>
                <Button
                  className="fy-control-button-primary"
                  disabled={writing}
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
              const active =
                selectedPresetAvailable && preset.id === selectedPreset?.id;
              return (
                <button
                  key={preset.id}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  disabled={busy || writing}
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

          {customTemplatesQuery.isError ? (
            <InlineNotice tone="error">
              <div>
                <span>
                  自定义模板列表暂时不可用；如当前使用自定义模板，已清空旧草稿并禁止提交。
                </span>{" "}
                <Button
                  disabled={busy || writing || customTemplatesQuery.isFetching}
                  onClick={() => void customTemplatesQuery.refetch()}
                >
                  重新加载模板
                </Button>
              </div>
            </InlineNotice>
          ) : null}

          {!selectedPresetAvailable ? (
            <InlineNotice tone="warning">
              {selectedPresetId === null
                ? (templateSelectionNotice ??
                  "当前未选择服务商或模板，请先选择服务商或自定义模板后再输入密钥。")
                : customTemplatesQuery.isPending ||
                    customTemplatesQuery.isFetching
                  ? "正在刷新自定义模板列表，确认模板有效前已禁止预览与写入。"
                  : customTemplatesQuery.isError
                    ? "自定义模板列表暂时不可用，已清空此前输入的 API Key 与预览，禁止提交。"
                    : "此前选中的自定义模板已不存在或被删除，已清空此前输入的 API Key 与预览；请重新选择服务商或模板。"}
            </InlineNotice>
          ) : null}

          {customTemplates.length > 0 && !customTemplatesQuery.isError ? (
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
                  const active =
                    selectedPresetAvailable && tpl.id === selectedPreset?.id;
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
                        disabled={busy || writing}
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
                          disabled={busy || writing}
                          aria-label={`编辑模板 ${tpl.name}`}
                          onClick={() =>
                            switchTemplateForm(emptyTemplateForm(tpl))
                          }
                        >
                          编辑
                        </Button>
                        <Button
                          disabled={busy || writing}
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
              {selectedPreset?.optionalDefaultApiKey
                ? "2. API Key（本地模型可留空）"
                : "2. 粘贴 API Key"}
            </strong>
            <Input
              type="password"
              disabled={busy || writing || !selectedPresetAvailable}
              value={selectedPresetAvailable ? apiKey : ""}
              onChange={(e) => {
                setApiKeyRevision((value) => value + 1);
                setApiKey(e.target.value);
                invalidateDraftPreview();
              }}
              placeholder={
                selectedPreset && selectedPresetAvailable
                  ? selectedPreset.optionalDefaultApiKey
                    ? `留空将使用本地占位符 ${selectedPreset.optionalDefaultApiKey}`
                    : `粘贴 ${selectedPreset.name} 的 API Key`
                  : "请先选择有效的服务商或自定义模板"
              }
              autoComplete="off"
            />
            {selectedPreset?.optionalDefaultApiKey &&
            selectedPresetAvailable ? (
              <small className="fy-models-muted">
                本机 Ollama 默认无需真实 API Key，留空将使用本地占位符{" "}
                <code>{selectedPreset.optionalDefaultApiKey}</code>
                （如已启用鉴权代理可直接填写密钥）。
              </small>
            ) : null}
          </label>

          <div className="fy-preset-batch-targets">
            <strong>3. 逐项勾选已确认安装的兼容 AI 软件</strong>
            {selectedPreset && selectedPresetAvailable ? (
              <>
                {!anySupportedTargetChecking &&
                eligibleSupportedTargetCount === 0 ? (
                  <InlineNotice tone="info">
                    当前模板下暂无已确认安装且可配置的应用，已禁止勾选与写入（绝不会为未安装或状态未知的软件自动预配）。
                  </InlineNotice>
                ) : null}
                <div className="fy-preset-batch-target-list">
                  {supportedTargetIds.map((item) => {
                    const mapping = selectedPreset.targets[item.id]!;
                    const blocked = Boolean(effectiveBlockedTargets[item.id]);
                    const readiness = readinessByTarget[item.id];
                    const selectable = !blocked && readiness.eligible;
                    return (
                      <label
                        key={item.id}
                        className="fy-preset-batch-target-row"
                      >
                        <Checkbox
                          checked={
                            selectable && effectiveTargets.includes(item.id)
                          }
                          disabled={!selectable || busy || writing}
                          onCheckedChange={(next) =>
                            toggleTarget(item.id, next)
                          }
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
                        ) : (
                          <Badge tone={readiness.badgeTone}>
                            {readiness.badgeLabel}
                          </Badge>
                        )}
                        <code className="fy-preset-batch-target-meta">
                          {mapping.modelId} · {mapping.protocol}
                        </code>
                        {!blocked && readiness.hint ? (
                          <span className="fy-preset-batch-paths">
                            {readiness.hint}
                          </span>
                        ) : null}
                      </label>
                    );
                  })}
                </div>
              </>
            ) : null}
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
                        disabled={busy || writing}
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
            <span>
              {applying
                ? "正在写入所选应用并核验结果，完成前请勿关闭窗口。"
                : "正在处理所选应用的配置…"}
            </span>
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
                          disabled={busy || writing}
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
                {activePreview.hasHeaderBlock
                  ? "检测到自定义请求头需单独核对，为防止静默丢失或覆盖已禁止写入；请先取消勾选受影响应用后重新预览，或前往单端模型设置单独处理。"
                  : "存在未就绪目标，请先处理下方提示或取消勾选未就绪应用后再重新预览。"}
              </InlineNotice>
            ) : null}
            <ul>
              {activePreview.items.map((item) => {
                const safeBaseUrl = sanitizeUrlForDisplay(item.baseUrl);
                const safeWarning = sanitizeDisplayWarning(item.warning);
                const headerNotice = describeHeaderProjection(item.headers, {
                  mode: "batch",
                  targetLabel: TARGET_LABEL_MAP[item.target],
                });
                return (
                  <li key={item.target}>
                    <div>
                      <strong>{TARGET_LABEL_MAP[item.target]}</strong> · 模型{" "}
                      <code>{item.modelId}</code> · 地址{" "}
                      <code>{safeBaseUrl}</code>
                    </div>
                    {item.paths.length > 0 ? (
                      <div className="fy-preset-batch-paths">
                        文件：{item.paths.join(" , ")}
                      </div>
                    ) : null}
                    {headerNotice ? (
                      <InlineNotice tone="warning">
                        <div>
                          <strong>{headerNotice.title}</strong>
                          <p className="fy-preset-batch-paths">
                            {headerNotice.affectedScope}
                          </p>
                          <p>{headerNotice.summary}</p>
                          {headerNotice.rows.length > 0 ? (
                            <ul
                              aria-label={`${TARGET_LABEL_MAP[item.target]} 自定义请求头核对项`}
                            >
                              {headerNotice.rows.map((row) => (
                                <li key={row.key}>
                                  <span>{row.sideLabel}</span> ·{" "}
                                  {row.redacted ? (
                                    <span>{row.displayName}</span>
                                  ) : (
                                    <code>{row.displayName}</code>
                                  )}{" "}
                                  · {row.kindLabel}
                                  {row.sensitive ? " · 敏感项（不展示值）" : ""}
                                  {" · "}
                                  {row.actionLabel}
                                  {row.reasonLabel
                                    ? `（${row.reasonLabel}）`
                                    : ""}
                                </li>
                              ))}
                            </ul>
                          ) : null}
                          <p className="fy-preset-batch-paths">
                            {headerNotice.nextStep}
                          </p>
                        </div>
                      </InlineNotice>
                    ) : null}
                    {safeWarning ? (
                      <InlineNotice tone="warning">{safeWarning}</InlineNotice>
                    ) : null}
                  </li>
                );
              })}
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
