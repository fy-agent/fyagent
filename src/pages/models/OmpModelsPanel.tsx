import { useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";

import { CopyablePath } from "../../shared/features/controls/CopyablePath";
import { InlineModelProbeButton } from "../../shared/features/controls/InlineModelProbeButton";
import {
  OMP_PROVIDER_APIS,
  isValidOmpModelId,
  ompErrorCode,
  ompErrorReceipt,
  type OmpChangedFile,
  type OmpFileStatus,
  type OmpProviderApi,
  type OmpProviderSummary,
  type OmpSavePreview,
  type OmpSaveRequest,
} from "../../shared/features/omp";
import type { WriteRequest } from "../../shared/features/write-receipts";
import { isChangeSnapshotId } from "../../shared/features/change-snapshots";
import { notifyUndoableChange } from "../../shared/features/change-snapshots-ui/undoToastStore";
import { useFeatures } from "../../shared/features/provider";
import {
  markFirstUseGuideCompleted,
  useOmpCliDiscovery,
  useOmpConfig,
} from "../../shared/features/queries";
import { Button } from "../../shared/ui/Button";
import { CatalogDetail } from "../../shared/ui/catalog";
import { Dialog } from "../../shared/ui/Dialog";
import {
  Badge,
  Checkbox,
  InlineNotice,
  Input,
  Spinner,
} from "../../shared/ui/primitives";
import { FieldFeedback, ModelsSection, type Notice } from "./feedback";
import {
  ModelsPanelHeader,
  NoticeView,
  useModelsDraftCommit,
} from "./modelsShared";
import {
  OMP_API_LABELS,
  OMP_NEW_TARGET,
  buildOmpSaveRequest,
  defaultOmpSelection,
  draftFromProvider,
  isEditableOmpProvider,
  planModels,
  providerById,
  validateOmpDraft,
  type OmpDraft,
  type OmpDraftErrors,
  type OmpKeySource,
  type OmpTargetSelection,
} from "./ompModels";
import {
  buildOmpWriteRequest,
  describeReceiptOutcome,
  type WriteOutcomeView,
} from "./writeReceipts";

const FILE_STATUS_COPY: Readonly<Record<OmpFileStatus, string>> = {
  ok: "已读取",
  notFound: "尚未创建（保存时新建）",
  legacyJsonOnly: "仅有旧版 models.json",
  invalidYaml: "YAML 无法解析",
};

const CHANGED_FILE_COPY: Readonly<Record<OmpChangedFile, string>> = {
  models:
    "更新 models.yml 中该供应商的地址、协议、鉴权引用与所列模型（保留其余注释与字段）",
  config: "更新 config.yml 中的 modelRoles.default（保留其余角色配置与注释）",
};

const KEY_SOURCE_LABELS: Readonly<Record<OmpKeySource, string>> = {
  keep: "保留现有引用",
  env: "环境变量名",
  command: "!命令引用",
};

interface PendingSave {
  request: OmpSaveRequest;
  preview: OmpSavePreview;
  revision: number;
  write: WriteRequest;
}

interface RetryableOmpApply {
  preview: OmpSavePreview;
  write: WriteRequest;
  revision: number;
}

function firstTimeCreationNotice(
  modelsStatus: OmpFileStatus,
  configStatus: OmpFileStatus,
): string | null {
  if (modelsStatus === "notFound" && configStatus === "notFound") {
    return "当前尚未创建 models.yml 和 config.yml。填写下方供应商与模型信息后点击“保存并应用”，将自动为你新建配置文件。";
  }
  if (modelsStatus === "notFound") {
    return "当前尚未创建 models.yml。填写下方供应商与模型信息后点击“保存并应用”，将自动为你新建该文件。";
  }
  if (configStatus === "notFound") {
    return "当前尚未创建 config.yml。勾选“设为 omp 默认模型”并保存时，将自动为你新建该文件。";
  }
  return null;
}

function keySummary(provider: OmpProviderSummary): string {
  if (provider.auth === "none") return "无需鉴权";
  if (provider.auth === "oauth") return "由 omp 登录管理";
  if (provider.hasCommandKey) return "已配置命令引用";
  if (provider.hasApiKey) return "已配置环境变量/密钥引用";
  return "未配置引用";
}

export function OmpModelsPanel({ active }: { active: boolean }) {
  const { ports } = useFeatures();
  const queryClient = useQueryClient();
  const configQuery = useOmpConfig(active);
  const cliQuery = useOmpCliDiscovery(active);
  const commit = useModelsDraftCommit();
  const saveOriginRef = useRef<HTMLElement | null>(null);
  const writeLockRef = useRef(false);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const [selection, setSelection] = useState<OmpTargetSelection | null>(null);
  const [draftState, setDraftState] = useState<{
    baseKey: string;
    draft: OmpDraft;
  } | null>(null);
  const [newModelId, setNewModelId] = useState("");
  const [errors, setErrors] = useState<OmpDraftErrors>({});
  const [notice, setNotice] = useState<Notice | null>(null);
  const [outcomeView, setOutcomeView] = useState<WriteOutcomeView | null>(null);
  const [showOutcomeDetails, setShowOutcomeDetails] = useState(false);
  const [retryableApply, setRetryableApply] =
    useState<RetryableOmpApply | null>(null);
  const [writeBlocked, setWriteBlocked] = useState(false);
  const [busy, setBusy] = useState(false);
  const [pendingSave, setPendingSave] = useState<PendingSave | null>(null);

  const read = configQuery.data;
  const effectiveSelection = selection ?? defaultOmpSelection(read);
  const selectedProvider = providerById(read, effectiveSelection);
  const editable = !selectedProvider || isEditableOmpProvider(selectedProvider);
  const baseKey = `${read?.modelsRevision ?? "none"}::${read?.configRevision ?? "none"}::${effectiveSelection}`;
  const draft =
    draftState && (draftState.baseKey === baseKey || commit.pending)
      ? draftState.draft
      : draftFromProvider(selectedProvider, read?.defaultModel ?? null);

  const updateDraft = (patch: Partial<OmpDraft>) => {
    commit.markDirty();
    setDraftState((prev) => {
      const current =
        prev && (prev.baseKey === baseKey || commit.pending)
          ? prev.draft
          : draftFromProvider(selectedProvider, read?.defaultModel ?? null);
      return { baseKey, draft: { ...current, ...patch } };
    });
    setRetryableApply(null);
    setPendingSave(null);
    setOutcomeView(null);
    setShowOutcomeDetails(false);
    setErrors({});
  };

  const handleSelectTarget = (next: OmpTargetSelection) => {
    setSelection(next);
    setDraftState(null);
    setRetryableApply(null);
    setPendingSave(null);
    setOutcomeView(null);
    setShowOutcomeDetails(false);
    setErrors({});
    setNotice(null);
  };

  const handleRecheck = async () => {
    if (writeLockRef.current || busy) return;
    setRetryableApply(null);
    setPendingSave(null);
    const result = await configQuery.refetch();
    void cliQuery.refetch();
    if (mountedRef.current && !result.isError && result.data) {
      setWriteBlocked(false);
      setOutcomeView(null);
      setShowOutcomeDetails(false);
      setNotice(null);
    }
  };

  const addModelId = () => {
    const trimmed = newModelId.trim();
    if (!trimmed) return;
    if (!isValidOmpModelId(trimmed)) {
      setErrors((prev) => ({
        ...prev,
        models: "模型 ID 不能为空，也不能以 / 开头或结尾。",
      }));
      return;
    }
    const merged = planModels(draft, selectedProvider);
    if (merged.some((m) => m.id === trimmed)) {
      setNewModelId("");
      return;
    }
    updateDraft({
      models: [...draft.models, { id: trimmed }],
      defaultModelId: draft.defaultModelId || trimmed,
    });
    setNewModelId("");
  };

  const removeDraftModel = (id: string) => {
    updateDraft({
      models: draft.models.filter((m) => m.id !== id),
      defaultModelId: draft.defaultModelId === id ? "" : draft.defaultModelId,
    });
  };

  const applyOmpPreview = async (
    preview: OmpSavePreview,
    write: WriteRequest,
    revision: number,
  ) => {
    try {
      const result = await ports.ompModels.applySave(
        {
          planId: preview.planId,
          planDigest: preview.planDigest,
        },
        write,
      );
      if (result.receipt && result.receipt.outcome !== "confirmed") {
        if (!mountedRef.current) return;
        const view = describeReceiptOutcome(result.receipt, {
          targetLabel: "omp",
        });
        setOutcomeView(view);
        setShowOutcomeDetails(false);
        setNotice(view.notice);
        if (view.blocksWrites) {
          setWriteBlocked(true);
          setRetryableApply(null);
        } else if (view.canRetrySameSubmit) {
          setRetryableApply({ preview, write, revision });
        } else {
          setRetryableApply(null);
        }
        return;
      }
      markFirstUseGuideCompleted(queryClient, ports);
      if (isChangeSnapshotId(result.snapshotId)) {
        notifyUndoableChange({
          snapshotId: result.snapshotId,
          summary: "保存 Oh My Pi (omp) 模型配置",
          apps: ["omp"],
        });
      }
      const reread = await configQuery.refetch();
      if (!mountedRef.current) return;
      if (reread.isError || !reread.data) {
        const unknownView = describeReceiptOutcome(null, {
          targetLabel: "omp",
        });
        setWriteBlocked(true);
        setRetryableApply(null);
        setOutcomeView(unknownView);
        setShowOutcomeDetails(false);
        setNotice(unknownView.notice);
        return;
      }
      setRetryableApply(null);
      setOutcomeView(null);
      setShowOutcomeDetails(false);
      setWriteBlocked(false);
      commit.commitRevision(revision);
      if (commit.isCurrentRevision(revision)) {
        setDraftState(null);
        setSelection(`existing:${result.provider.id}`);
      }
      setNotice({
        tone: "info",
        title: "已写入 omp 配置文件",
        description:
          "请退出正在运行的 omp 会话后重新启动，新会话将读取最新模型设置。",
      });
    } catch (err) {
      if (!mountedRef.current) return;
      const receipt = ompErrorReceipt(err);
      const code = ompErrorCode(err);
      const view = describeReceiptOutcome(receipt, {
        targetLabel: "omp",
        ...(receipt === null && code === "stale"
          ? {
              legacyOutcome: "not_written" as const,
              legacyReason: "external_change",
            }
          : {}),
      });
      setOutcomeView(view);
      setShowOutcomeDetails(false);
      setNotice(view.notice);
      if (view.blocksWrites) {
        setWriteBlocked(true);
        setRetryableApply(null);
      } else if (view.canRetrySameSubmit) {
        setRetryableApply({ preview, write, revision });
      } else {
        setRetryableApply(null);
      }
    }
  };

  const handleSave = async () => {
    if (!read || writeLockRef.current || busy || !editable || writeBlocked)
      return;
    const nextErrors = validateOmpDraft(draft, selectedProvider, read);
    if (Object.keys(nextErrors).length > 0) {
      setErrors(nextErrors);
      return;
    }
    writeLockRef.current = true;
    setBusy(true);
    setNotice(null);
    setOutcomeView(null);
    setShowOutcomeDetails(false);
    setRetryableApply(null);
    const rev = commit.captureRevision();
    const expectedRevision = `${read.modelsRevision}|${read.configRevision}`;
    let preview: OmpSavePreview;
    let request: OmpSaveRequest;
    try {
      request = buildOmpSaveRequest(draft, selectedProvider, read);
      preview = await ports.ompModels.previewSave(request);
    } catch (err) {
      const code = ompErrorCode(err);
      setNotice({
        tone: "error",
        title:
          code === "stale"
            ? "配置文件已在外部修改，请先点击“重新读取”"
            : code === "invalid_input"
              ? "输入参数不符合 omp YAML 规范，请检查字段"
              : "保存 omp 配置前校验失败",
      });
      writeLockRef.current = false;
      setBusy(false);
      return;
    }
    const write = buildOmpWriteRequest(preview, expectedRevision);
    if (preview.warnings.length > 0) {
      setPendingSave({ request, preview, revision: rev, write });
      writeLockRef.current = false;
      setBusy(false);
      return;
    }
    if (preview.changedFiles.length === 0) {
      setNotice({
        tone: "info",
        title: "配置未变化，无需修改文件。",
      });
      writeLockRef.current = false;
      setBusy(false);
      return;
    }
    try {
      await applyOmpPreview(preview, write, rev);
    } finally {
      writeLockRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  };

  const handleConfirmApply = async () => {
    if (!pendingSave || writeLockRef.current || busy || writeBlocked) return;
    const currentPending = pendingSave;
    setPendingSave(null);
    writeLockRef.current = true;
    setBusy(true);
    setNotice(null);
    setOutcomeView(null);
    setShowOutcomeDetails(false);
    try {
      await applyOmpPreview(
        currentPending.preview,
        currentPending.write,
        currentPending.revision,
      );
    } finally {
      writeLockRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  };

  const handleRetrySameApply = async () => {
    if (!retryableApply || writeLockRef.current || busy || writeBlocked) return;
    const currentRetry = retryableApply;
    writeLockRef.current = true;
    setBusy(true);
    setNotice(null);
    setOutcomeView(null);
    setShowOutcomeDetails(false);
    try {
      await applyOmpPreview(
        currentRetry.preview,
        currentRetry.write,
        currentRetry.revision,
      );
    } finally {
      writeLockRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  };

  const mergedModels = planModels(draft, selectedProvider);
  const blockedReason =
    read?.modelsFileStatus === "legacyJsonOnly"
      ? {
          tone: "error" as const,
          title: "检测到旧版 models.json",
          description:
            "请先在终端运行一次 omp 自动迁移生成 models.yml，再点击“重新读取”。",
        }
      : read?.modelsFileStatus === "invalidYaml" ||
          read?.configFileStatus === "invalidYaml"
        ? {
            tone: "error" as const,
            title: "omp YAML 语法无法解析",
            description:
              "FyAgent 不会覆盖无法解析的文件。请先修复 YAML 语法后再重新读取。",
          }
        : null;

  const firstCreateGuide =
    !blockedReason && read
      ? firstTimeCreationNotice(read.modelsFileStatus, read.configFileStatus)
      : null;

  return (
    <CatalogDetail
      className="fy-models-config-panel"
      ariaLabel="Oh My Pi (omp) 模型配置"
    >
      <ModelsPanelHeader
        title="Oh My Pi (omp)"
        summary="管理 omp 的自定义供应商、模型列表与默认模型。"
        pending={commit.pending}
      >
        <Button
          disabled={configQuery.isFetching || busy}
          onClick={() => void handleRecheck()}
        >
          重新读取
        </Button>
        <Button
          className="fy-control-button-primary"
          disabled={
            busy ||
            configQuery.isPending ||
            !read ||
            Boolean(blockedReason) ||
            writeBlocked ||
            !editable
          }
          onClick={(e) => {
            saveOriginRef.current = e.currentTarget;
            void handleSave();
          }}
        >
          {busy ? "保存中…" : writeBlocked ? "请先重新检查" : "保存并应用"}
        </Button>
      </ModelsPanelHeader>

      {blockedReason ? (
        <NoticeView notice={blockedReason} />
      ) : outcomeView ? (
        <div data-testid="omp-write-outcome">
          <NoticeView notice={outcomeView.notice} />
          <div className="fy-models-actions">
            <Badge tone={outcomeView.badgeTone}>{outcomeView.badgeLabel}</Badge>
            {outcomeView.outcome === "not_written" ? (
              <>
                <Button
                  disabled={busy}
                  onClick={() => setShowOutcomeDetails((prev) => !prev)}
                >
                  {showOutcomeDetails ? "收起设置信息" : "检查设置"}
                </Button>
                {outcomeView.canRetrySameSubmit && retryableApply ? (
                  <Button
                    className="fy-control-button-primary"
                    disabled={busy}
                    onClick={() => void handleRetrySameApply()}
                  >
                    重试
                  </Button>
                ) : (
                  <Button
                    disabled={busy || configQuery.isFetching}
                    onClick={() => void handleRecheck()}
                  >
                    重新检查
                  </Button>
                )}
              </>
            ) : outcomeView.outcome === "rollback_verified" ? (
              <>
                <Button
                  disabled={busy}
                  onClick={() => setShowOutcomeDetails((prev) => !prev)}
                >
                  {showOutcomeDetails ? "收起详情" : "查看详情"}
                </Button>
                {retryableApply ? (
                  <Button
                    className="fy-control-button-primary"
                    disabled={busy}
                    onClick={() => void handleRetrySameApply()}
                  >
                    重试
                  </Button>
                ) : null}
              </>
            ) : outcomeView.outcome === "rollback_failed" ? (
              <>
                <Button
                  disabled={busy}
                  onClick={() => setShowOutcomeDetails((prev) => !prev)}
                >
                  {showOutcomeDetails ? "收起受影响文件" : "查看受影响文件"}
                </Button>
                <Button
                  className="fy-control-button-primary"
                  disabled={busy || configQuery.isFetching}
                  onClick={() => void handleRecheck()}
                >
                  重新检查
                </Button>
              </>
            ) : (
              <Button
                className="fy-control-button-primary"
                disabled={busy || configQuery.isFetching}
                onClick={() => void handleRecheck()}
              >
                重新检查
              </Button>
            )}
          </div>
          {showOutcomeDetails && read ? (
            <InlineNotice tone="info">
              {outcomeView.stageLabel
                ? `中断阶段：${outcomeView.stageLabel}。`
                : null}
              涉及文件：<code>{read.modelsPath}</code>、
              <code>{read.configPath}</code>。
              {outcomeView.outcome === "rollback_failed"
                ? "请检查上述文件内容，或在右上角变更历史中进行恢复后再重新检查。"
                : null}
            </InlineNotice>
          ) : null}
        </div>
      ) : (
        <NoticeView notice={notice} />
      )}

      {configQuery.isPending ? (
        <div className="fy-models-loading">
          <Spinner label="正在读取 omp 配置" />
          <span>正在读取 omp 配置文件…</span>
        </div>
      ) : configQuery.isError || !read ? (
        <InlineNotice tone="error">
          {ompErrorCode(configQuery.error) === "config"
            ? "omp 配置文件存在 YAML 语法错误，请先修复后重新读取。"
            : "无法读取 omp 配置目录，请检查文件权限后重试。"}
        </InlineNotice>
      ) : (
        <div className="fy-models-sections">
          <ModelsSection title="运行环境与配置文件">
            <p className="fy-models-hint">
              Profile：<strong>{read.profile}</strong> · CLI 状态：
              {cliQuery.data?.detected
                ? `已检测${cliQuery.data.version ? ` (v${cliQuery.data.version})` : ""}`
                : "未安装 omp（仍可先写好配置）"}
            </p>
            {firstCreateGuide ? (
              <InlineNotice tone="info">{firstCreateGuide}</InlineNotice>
            ) : null}
            <div className="fy-models-paths">
              <div>
                <span>
                  models.yml（{FILE_STATUS_COPY[read.modelsFileStatus]}）
                </span>
                <CopyablePath value={read.modelsPath} label="models.yml 路径" />
              </div>
              <div>
                <span>
                  config.yml（{FILE_STATUS_COPY[read.configFileStatus]}）
                </span>
                <CopyablePath value={read.configPath} label="config.yml 路径" />
              </div>
            </div>
          </ModelsSection>

          <ModelsSection
            title="选择或新建供应商"
            invalid={Boolean(errors.providerId)}
          >
            <div
              className="fy-models-chip-row"
              role="group"
              aria-label="omp 供应商选择"
            >
              {read.providers.map((prov) => {
                const targetKey: OmpTargetSelection = `existing:${prov.id}`;
                return (
                  <Button
                    key={prov.id}
                    className={
                      effectiveSelection === targetKey
                        ? "fy-control-button-primary"
                        : undefined
                    }
                    onClick={() => handleSelectTarget(targetKey)}
                  >
                    {prov.id} ({prov.models.length})
                  </Button>
                );
              })}
              <Button
                className={
                  effectiveSelection === OMP_NEW_TARGET
                    ? "fy-control-button-primary"
                    : undefined
                }
                onClick={() => handleSelectTarget(OMP_NEW_TARGET)}
              >
                + 新建供应商
              </Button>
            </div>

            {!selectedProvider ? (
              <label className="fy-models-field">
                <span>供应商 ID</span>
                <Input
                  value={draft.providerId}
                  onChange={(e) => updateDraft({ providerId: e.target.value })}
                  placeholder="例如 fyagent-deepseek"
                  disabled={Boolean(blockedReason)}
                />
                {errors.providerId ? (
                  <FieldFeedback
                    notice={{ tone: "error", title: errors.providerId }}
                  />
                ) : null}
              </label>
            ) : (
              <p className="fy-models-hint">
                当前编辑：<strong>{selectedProvider.id}</strong> ·{" "}
                {keySummary(selectedProvider)}
              </p>
            )}

            {!editable ? (
              <InlineNotice tone="info">
                该供应商使用非 OpenAI 兼容协议（{selectedProvider?.api}
                ），为保护私有字段仅展示只读状态，请在 omp 内直接编辑。
              </InlineNotice>
            ) : null}
          </ModelsSection>

          {editable ? (
            <>
              <ModelsSection
                title="接口地址与密钥"
                invalid={Boolean(errors.baseUrl || errors.keyRef)}
              >
                <label className="fy-models-field">
                  <span>Base URL</span>
                  <Input
                    value={draft.baseUrl}
                    onChange={(e) => updateDraft({ baseUrl: e.target.value })}
                    placeholder="https://api.deepseek.com/v1"
                    disabled={Boolean(blockedReason)}
                  />
                  {errors.baseUrl ? (
                    <FieldFeedback
                      notice={{ tone: "error", title: errors.baseUrl }}
                    />
                  ) : null}
                </label>

                <div className="fy-models-field">
                  <span>协议类型</span>
                  <div className="fy-models-chip-row">
                    {OMP_PROVIDER_APIS.map((api: OmpProviderApi) => (
                      <Button
                        key={api}
                        className={
                          draft.api === api
                            ? "fy-control-button-primary"
                            : undefined
                        }
                        onClick={() => updateDraft({ api })}
                      >
                        {OMP_API_LABELS[api]}
                      </Button>
                    ))}
                  </div>
                </div>

                <div className="fy-models-checkbox-row fy-models-checkbox-row-inline">
                  <Checkbox
                    checked={draft.auth === "none"}
                    onCheckedChange={(noAuth) =>
                      updateDraft({
                        auth: noAuth
                          ? "none"
                          : selectedProvider?.auth === "oauth"
                            ? "oauth"
                            : "apiKey",
                      })
                    }
                    label="本地无鉴权模型（auth: none）"
                  />
                  <span>本地无鉴权模型（如 Ollama）</span>
                </div>

                {draft.auth === "apiKey" ? (
                  <div className="fy-models-field">
                    <span>API 密钥来源</span>
                    <div className="fy-models-chip-row">
                      {(["keep", "env", "command"] as const)
                        .filter(
                          (mode) =>
                            mode !== "keep" || selectedProvider?.hasApiKey,
                        )
                        .map((mode) => (
                          <Button
                            key={mode}
                            className={
                              draft.keySource === mode
                                ? "fy-control-button-primary"
                                : undefined
                            }
                            onClick={() => updateDraft({ keySource: mode })}
                          >
                            {KEY_SOURCE_LABELS[mode]}
                          </Button>
                        ))}
                    </div>
                    {draft.keySource === "env" ? (
                      <Input
                        value={draft.envName}
                        onChange={(e) =>
                          updateDraft({ envName: e.target.value })
                        }
                        placeholder="例如 DEEPSEEK_API_KEY"
                      />
                    ) : draft.keySource === "command" ? (
                      <Input
                        value={draft.commandRef}
                        onChange={(e) =>
                          updateDraft({ commandRef: e.target.value })
                        }
                        placeholder="例如 !op read op://Private/DeepSeek/credential"
                      />
                    ) : null}
                    {errors.keyRef ? (
                      <FieldFeedback
                        notice={{ tone: "error", title: errors.keyRef }}
                      />
                    ) : null}
                  </div>
                ) : null}
              </ModelsSection>

              <ModelsSection
                title="模型列表与默认模型"
                invalid={Boolean(errors.models || errors.defaultModel)}
              >
                <div className="fy-models-inline-input">
                  <Input
                    value={newModelId}
                    onChange={(e) => setNewModelId(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        addModelId();
                      }
                    }}
                    placeholder="输入模型 ID（如 deepseek-chat）后回车或点添加"
                  />
                  <Button onClick={addModelId}>添加模型</Button>
                </div>

                {mergedModels.length > 0 ? (
                  <div className="fy-models-chip-row">
                    {mergedModels.map((m) => {
                      const fromDraft = draft.models.some((d) => d.id === m.id);
                      const isSavedOnProvider = Boolean(
                        selectedProvider?.models.some((s) => s.id === m.id),
                      );
                      return (
                        <span key={m.id} className="fy-models-chip">
                          <code>{m.id}</code>
                          {selectedProvider && isSavedOnProvider ? (
                            <InlineModelProbeButton
                              target="omp"
                              providerId={selectedProvider.id}
                              modelId={m.id}
                              configRevision={`${baseKey}:${configQuery.dataUpdatedAt}:${selectedProvider.baseUrl}`}
                              disabled={busy}
                            />
                          ) : null}
                          {fromDraft ? (
                            <Button
                              onClick={() => removeDraftModel(m.id)}
                              aria-label={`移除 ${m.id}`}
                            >
                              ×
                            </Button>
                          ) : null}
                        </span>
                      );
                    })}
                  </div>
                ) : null}
                {errors.models ? (
                  <FieldFeedback
                    notice={{ tone: "error", title: errors.models }}
                  />
                ) : null}

                <div className="fy-models-checkbox-row fy-models-checkbox-row-inline">
                  <Checkbox
                    checked={draft.setDefault}
                    onCheckedChange={(checked) =>
                      updateDraft({
                        setDefault: checked,
                        defaultModelId:
                          draft.defaultModelId || mergedModels[0]?.id || "",
                      })
                    }
                    label="设为 omp 默认模型"
                  />
                  <span>设为 omp 默认模型</span>
                </div>

                {draft.setDefault && mergedModels.length > 0 ? (
                  <div className="fy-models-chip-row">
                    {mergedModels.map((m) => (
                      <Button
                        key={m.id}
                        className={
                          draft.defaultModelId === m.id
                            ? "fy-control-button-primary"
                            : undefined
                        }
                        onClick={() => updateDraft({ defaultModelId: m.id })}
                      >
                        {m.id}
                      </Button>
                    ))}
                  </div>
                ) : null}
                {errors.defaultModel ? (
                  <FieldFeedback
                    notice={{ tone: "error", title: errors.defaultModel }}
                  />
                ) : null}
              </ModelsSection>
            </>
          ) : null}
        </div>
      )}

      <Dialog
        open={pendingSave !== null}
        originRef={saveOriginRef}
        onOpenChange={(open) => {
          if (!open) setPendingSave(null);
        }}
        title="确认写入 omp 配置"
        description="将更新以下配置文件，并自动备份原文件。"
        actions={
          pendingSave ? (
            <>
              <Button onClick={() => setPendingSave(null)}>取消</Button>
              <Button
                className="fy-control-button-primary"
                disabled={busy}
                onClick={() => void handleConfirmApply()}
              >
                确认写入
              </Button>
            </>
          ) : undefined
        }
      >
        {pendingSave ? (
          <div className="fy-models-preview-summary">
            <p>
              目标供应商：<strong>{pendingSave.preview.provider.id}</strong>（共{" "}
              {pendingSave.preview.provider.models.length} 个模型）
            </p>
            {pendingSave.preview.defaultModel ? (
              <p>
                默认模型：<code>{pendingSave.preview.defaultModel}</code>
              </p>
            ) : null}
            {pendingSave.preview.warnings.length > 0 ? (
              <InlineNotice tone="warning">
                <ul>
                  {pendingSave.preview.warnings.map((warning) => (
                    <li key={warning}>{warning}</li>
                  ))}
                </ul>
              </InlineNotice>
            ) : null}
            {pendingSave.preview.changedFiles.length === 0 ? (
              <InlineNotice tone="info">
                配置未变化，无需修改文件。
              </InlineNotice>
            ) : (
              <ul>
                {pendingSave.preview.changedFiles.map((file) => (
                  <li key={file}>{CHANGED_FILE_COPY[file]}</li>
                ))}
              </ul>
            )}
          </div>
        ) : null}
      </Dialog>
    </CatalogDetail>
  );
}
