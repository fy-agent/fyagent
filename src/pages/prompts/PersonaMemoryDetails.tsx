import { PlusIcon } from "@phosphor-icons/react/dist/csr/Plus";
import { useState, type MouseEvent } from "react";
import type { AgentCatalogId } from "../../shared/features/directory";
import {
  WORKBENCH_MEMORY_DIRECT_AGENT_ID,
  WORKBENCH_MEMORY_MAX_TEXT_CHARS,
  containsSuspectedSensitiveContent,
  countUnicodeChars,
  validateMemoryText,
  type Capture,
  type Item,
  type WorkbenchMemorySnapshot,
} from "../../shared/features/workbench-memory";
import {
  type WorkbenchRulesDecision,
  type WorkbenchRulesFilename,
  type WorkbenchRulesPreview,
} from "../../shared/features/workbench-rules";
import { Button } from "../../shared/ui/Button";
import { ConfirmDialog, Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { Badge, InlineNotice, Spinner } from "../../shared/ui/primitives";
import {
  ConfirmCaptureDialog,
  type ConfirmCapturePayload,
} from "../memory/workbench/ConfirmCaptureDialog";
import {
  describeMemoryOrigin,
  excerptUnicode,
  formatExpiryDate,
  formatMemoryTimestamp,
  getMemoryAgentOption,
} from "../memory/workbench/helpers";
import { NarrowAgentsDialog } from "../memory/workbench/NarrowAgentsDialog";
import { RulesSyncDialog } from "../memory/workbench/RulesSyncDialog";

export type FeedbackNotice = {
  readonly tone: "info" | "warning" | "error";
  readonly message: string;
};

export interface ActiveRulesPreview {
  readonly preview: WorkbenchRulesPreview;
  readonly expectedRevision: string;
  readonly itemVersion: number;
  readonly expiresAtMs: number;
}

function CreateCaptureForm({
  projectName,
  validScope,
  projectLoading,
  snapshotReady,
  verificationRequired,
  pending,
  serverError,
  onRetryProject,
  onCancel,
  onSubmit,
}: {
  readonly projectName: string | null;
  readonly validScope: string | null;
  readonly projectLoading: boolean;
  readonly snapshotReady: boolean;
  readonly verificationRequired: boolean;
  readonly pending: boolean;
  readonly serverError: string | null;
  readonly onRetryProject: () => void;
  readonly onCancel: () => void;
  readonly onSubmit: (text: string) => void;
}) {
  const [draft, setDraft] = useState("");

  if (projectLoading) {
    return (
      <div className="fy-wm-form">
        <span className="fy-wm-busy-inline">
          <Spinner label="正在核对当前项目" />
          <span>正在核对当前项目…</span>
        </span>
      </div>
    );
  }

  if (validScope === null) {
    return (
      <div className="fy-wm-form">
        <InlineNotice tone="warning">
          当前未打开工作台项目。长期记忆候选按项目边界隔离保存，请先在工作台选择项目后再新增记忆。
        </InlineNotice>
        <div className="fy-wm-dialog-footer">
          <Button onClick={onCancel}>关闭</Button>
          <Button
            className="fy-control-button-primary"
            onClick={onRetryProject}
          >
            重新读取项目
          </Button>
        </div>
      </div>
    );
  }

  const chars = countUnicodeChars(draft);
  const sensitive = containsSuspectedSensitiveContent(draft);
  const validation = draft.length > 0 ? validateMemoryText(draft) : null;
  const draftError =
    draft.length === 0
      ? null
      : chars > WORKBENCH_MEMORY_MAX_TEXT_CHARS
        ? `正文不能超过 ${WORKBENCH_MEMORY_MAX_TEXT_CHARS} 个字符。`
        : sensitive
          ? "检测到疑似密钥、口令或敏感信息，请先删除后再保存。"
          : draft.trim().length > 0 && validation && !validation.ok
            ? "正文包含不受支持的字符，请检查后再试。"
            : null;

  const writesLocked = pending || verificationRequired || !snapshotReady;
  const canSubmit =
    !writesLocked && draft.trim().length > 0 && draftError === null;

  return (
    <form
      className="fy-wm-form"
      onSubmit={(event) => {
        event.preventDefault();
        if (canSubmit) {
          onSubmit(draft);
        }
      }}
    >
      {projectName ? (
        <p className="fy-wm-meta">当前项目：{projectName}</p>
      ) : null}

      {verificationRequired ? (
        <InlineNotice tone="warning">
          当前记忆状态需要重新读取核对后才能继续写入。
        </InlineNotice>
      ) : !snapshotReady ? (
        <InlineNotice tone="warning">
          当前项目记忆暂未读取完成，请先刷新列表后再新增记忆。
        </InlineNotice>
      ) : null}

      <div className="fy-wm-field">
        <div className="fy-wm-field-header">
          <label htmlFor="pm-capture-input" className="fy-wm-label">
            待审记忆正文
          </label>
          <span
            className={
              chars > WORKBENCH_MEMORY_MAX_TEXT_CHARS
                ? "fy-wm-counter fy-wm-counter-over"
                : "fy-wm-counter"
            }
          >
            {chars} / {WORKBENCH_MEMORY_MAX_TEXT_CHARS}
          </span>
        </div>
        <textarea
          id="pm-capture-input"
          aria-label="待审记忆正文"
          className="fy-control-textarea fy-wm-textarea"
          rows={4}
          value={draft}
          disabled={writesLocked}
          aria-invalid={draftError !== null}
          placeholder="输入想记住的项目约定或偏好，例如输出格式、术语约束"
          onChange={(event) => setDraft(event.target.value)}
        />
        {draftError ? (
          <InlineNotice tone="error">{draftError}</InlineNotice>
        ) : null}
      </div>

      <p className="fy-wm-hint">
        仅加入本项目待审收件箱，审核确认范围与授权软件前绝不会自动使用。请勿记录密钥、口令或隐私证件号。
      </p>

      {serverError ? (
        <InlineNotice tone="error">{serverError}</InlineNotice>
      ) : null}

      <div className="fy-wm-dialog-footer">
        <Button onClick={onCancel} disabled={pending}>
          取消
        </Button>
        <Button
          type="submit"
          className="fy-control-button-primary"
          disabled={!canSubmit}
        >
          {pending ? "保存中…" : "加入待审"}
        </Button>
      </div>
    </form>
  );
}

export function CreateMemoryButton({
  originRef,
  disabled,
  onOpen,
}: {
  readonly originRef: DialogOriginRef;
  readonly disabled: boolean;
  readonly onOpen: () => void;
}) {
  return (
    <Button
      className="fy-pm-create-btn"
      dialogOriginRef={originRef}
      disabled={disabled}
      onClick={onOpen}
    >
      <PlusIcon size={14} aria-hidden="true" />
      <span>新增记忆</span>
    </Button>
  );
}

export function CaptureEntryActions({
  capture,
  originRef,
  disabled,
  onReview,
  onDismiss,
}: {
  readonly capture: Capture;
  readonly originRef: DialogOriginRef;
  readonly disabled: boolean;
  readonly onReview: (capture: Capture) => void;
  readonly onDismiss: (capture: Capture) => void;
}) {
  const stopAndRun = (
    event: MouseEvent<HTMLButtonElement>,
    run: () => void,
  ) => {
    event.stopPropagation();
    run();
  };

  return (
    <div className="fy-pm-row-actions">
      <Button
        className="fy-pm-row-act fy-pm-row-act-accent"
        dialogOriginRef={originRef}
        disabled={disabled}
        onClick={(event) => stopAndRun(event, () => onReview(capture))}
      >
        审核并确认
      </Button>
      <Button
        className="fy-pm-row-act"
        disabled={disabled}
        onClick={(event) => stopAndRun(event, () => onDismiss(capture))}
      >
        丢弃
      </Button>
    </div>
  );
}

export function CaptureEntryDetail({
  capture,
  projectName,
}: {
  readonly capture: Capture;
  readonly projectName: string | null;
}) {
  const originDisplay = describeMemoryOrigin(capture.origin, capture.locator);
  return (
    <div className="fy-pm-detail">
      <div className="fy-pm-detail-badges">
        <Badge tone="warning">待审核（未使用）</Badge>
        <Badge tone={originDisplay.tone}>{originDisplay.label}</Badge>
        {capture.reviewDue ? <Badge tone="danger">需要尽快审核</Badge> : null}
        {projectName ? <Badge tone="neutral">项目：{projectName}</Badge> : null}
      </div>
      <div className="fy-pm-detail-meta">
        <span>记录时间：{formatMemoryTimestamp(capture.capturedAtMs)}</span>
        {capture.origin === "repository" ? (
          <span>来源定位：{capture.locator}</span>
        ) : null}
      </div>
      <p className="fy-pm-detail-note">
        仅保存在当前项目待审收件箱，核对措辞并确认生效范围与授权软件后才会被使用。
      </p>
    </div>
  );
}

export function ItemEntryActions({
  item,
  originRef,
  disabled,
  onTogglePause,
  onWithdraw,
}: {
  readonly item: Item;
  readonly originRef: DialogOriginRef;
  readonly disabled: boolean;
  readonly onTogglePause: (item: Item) => void;
  readonly onWithdraw: (item: Item) => void;
}) {
  const stopAndRun = (
    event: MouseEvent<HTMLButtonElement>,
    run: () => void,
  ) => {
    event.stopPropagation();
    run();
  };

  return (
    <div className="fy-pm-row-actions">
      {item.expired ? (
        <Badge tone="warning">已到期</Badge>
      ) : (
        <Button
          className={
            item.paused ? "fy-pm-row-act fy-pm-row-act-accent" : "fy-pm-row-act"
          }
          disabled={disabled}
          onClick={(event) => stopAndRun(event, () => onTogglePause(item))}
        >
          {item.paused ? "恢复使用" : "暂停使用"}
        </Button>
      )}
      <Button
        className="fy-pm-row-act fy-control-button-danger"
        dialogOriginRef={originRef}
        disabled={disabled}
        onClick={(event) => stopAndRun(event, () => onWithdraw(item))}
      >
        撤回
      </Button>
    </div>
  );
}

export function ItemEntryDetail({
  item,
  projectName,
  hasRuleConflict,
  eligibleRuleFiles,
  writesLocked,
  originRef,
  onPreviewRules,
  onNarrow,
}: {
  readonly item: Item;
  readonly projectName: string | null;
  readonly hasRuleConflict: boolean;
  readonly eligibleRuleFiles: readonly WorkbenchRulesFilename[];
  readonly writesLocked: boolean;
  readonly originRef: DialogOriginRef;
  readonly onPreviewRules: (
    item: Item,
    filename: WorkbenchRulesFilename,
  ) => void;
  readonly onNarrow: (item: Item) => void;
}) {
  const originDisplay = describeMemoryOrigin(item.origin, item.locator);
  const canNarrow = !writesLocked && item.allowedAgents.length > 1;

  return (
    <div className="fy-pm-detail">
      <div className="fy-pm-detail-badges">
        <Badge tone={item.scope === "project" ? "accent" : "neutral"}>
          {item.scope === "project"
            ? projectName
              ? `本项目 · ${projectName}`
              : "本项目"
            : "个人通用"}
        </Badge>
        {item.expired ? (
          <Badge tone="warning">已到期（停用）</Badge>
        ) : item.paused ? (
          <Badge tone="warning">已暂停</Badge>
        ) : (
          <Badge tone="ok">生效中</Badge>
        )}
        <Badge tone={originDisplay.tone}>{originDisplay.label}</Badge>
        {item.ruleKey !== null ? (
          <Badge tone="neutral">规则键：{item.ruleKey}</Badge>
        ) : null}
        {hasRuleConflict ? <Badge tone="warning">同名规则键</Badge> : null}
      </div>

      <div className="fy-pm-detail-agents">
        <span className="fy-wm-meta">授权软件：</span>
        {item.allowedAgents.map((agentId) => (
          <Badge
            key={agentId}
            tone={
              agentId === WORKBENCH_MEMORY_DIRECT_AGENT_ID
                ? "accent"
                : "neutral"
            }
          >
            {getMemoryAgentOption(agentId).badgeLabel}
          </Badge>
        ))}
      </div>

      <div className="fy-pm-detail-meta">
        <span>记录时间：{formatMemoryTimestamp(item.capturedAtMs)}</span>
        <span>
          {item.expiresAtMs === null
            ? "有效期限：人工管理（不过期）"
            : item.expired
              ? `已于 ${formatExpiryDate(item.expiresAtMs)} 到期`
              : `到期：${formatExpiryDate(item.expiresAtMs)}`}
        </span>
        {item.origin === "repository" ? (
          <span>来源定位：{item.locator}</span>
        ) : null}
      </div>

      <div className="fy-pm-detail-actions">
        {eligibleRuleFiles.map((filename) => (
          <Button
            key={filename}
            className="fy-pm-row-act"
            dialogOriginRef={originRef}
            disabled={writesLocked}
            onClick={(event) => {
              event.stopPropagation();
              onPreviewRules(item, filename);
            }}
          >
            预览同步 {filename}
          </Button>
        ))}
        <Button
          className="fy-pm-row-act"
          dialogOriginRef={originRef}
          disabled={!canNarrow}
          title={
            item.allowedAgents.length <= 1
              ? "仅剩 1 个授权软件，无法继续缩小"
              : undefined
          }
          onClick={(event) => {
            event.stopPropagation();
            onNarrow(item);
          }}
        >
          缩小授权
        </Button>
      </div>
    </div>
  );
}

export function PersonaMemoriesOverlay({
  visible,
  createOpen,
  createSessionKey,
  createOriginRef,
  dialogOriginRef,
  projectName,
  validScope,
  projectLoading,
  snapshot,
  isBusy,
  writesLocked,
  verificationRequired,
  feedback,
  createServerError,
  confirmTarget,
  confirmServerError,
  existingRuleKeys,
  narrowTarget,
  withdrawTarget,
  validRulesPreview,
  onCloseCreate,
  onRetryProject,
  onSubmitCapture,
  onRefreshVerify,
  onRetryCleanup,
  onCloseConfirm,
  onConfirmCapture,
  onCloseNarrow,
  onNarrowAgents,
  onCloseWithdraw,
  onWithdrawConfirm,
  onCloseRulesPreview,
  onConfirmRules,
  onRetryRulesPreview,
}: {
  readonly visible: boolean;
  readonly createOpen: true | null;
  readonly createSessionKey: string;
  readonly createOriginRef: DialogOriginRef;
  readonly dialogOriginRef: DialogOriginRef;
  readonly projectName: string | null;
  readonly validScope: string | null;
  readonly projectLoading: boolean;
  readonly snapshot: WorkbenchMemorySnapshot | null;
  readonly isBusy: boolean;
  readonly writesLocked: boolean;
  readonly verificationRequired: boolean;
  readonly feedback: FeedbackNotice | null;
  readonly createServerError: string | null;
  readonly confirmTarget: Capture | null;
  readonly confirmServerError: string | null;
  readonly existingRuleKeys: ReadonlySet<string>;
  readonly narrowTarget: Item | null;
  readonly withdrawTarget: Item | null;
  readonly validRulesPreview: ActiveRulesPreview | null;
  readonly onCloseCreate: () => void;
  readonly onRetryProject: () => void;
  readonly onSubmitCapture: (text: string) => void;
  readonly onRefreshVerify: () => void;
  readonly onRetryCleanup: () => void;
  readonly onCloseConfirm: () => void;
  readonly onConfirmCapture: (payload: ConfirmCapturePayload) => void;
  readonly onCloseNarrow: () => void;
  readonly onNarrowAgents: (allowedAgents: AgentCatalogId[]) => void;
  readonly onCloseWithdraw: () => void;
  readonly onWithdrawConfirm: () => void;
  readonly onCloseRulesPreview: () => void;
  readonly onConfirmRules: (decision: WorkbenchRulesDecision) => void;
  readonly onRetryRulesPreview: () => void;
}) {
  const showFeedbackBanner =
    visible &&
    feedback !== null &&
    !(createOpen !== null && createServerError === feedback.message) &&
    !(confirmTarget !== null && confirmServerError === feedback.message);
  const showCleanupBanner =
    visible && snapshot !== null && snapshot.cleanupPending > 0;

  return (
    <>
      {showFeedbackBanner || showCleanupBanner ? (
        <div className="fy-pm-overlay-notices">
          {showFeedbackBanner && feedback ? (
            <InlineNotice tone={feedback.tone}>
              <div className="fy-pm-notice-row">
                <span>{feedback.message}</span>
                {verificationRequired ? (
                  <Button
                    className="fy-control-button-primary"
                    disabled={isBusy}
                    onClick={onRefreshVerify}
                  >
                    重新读取核对
                  </Button>
                ) : null}
              </div>
            </InlineNotice>
          ) : null}

          {showCleanupBanner && snapshot ? (
            <InlineNotice tone="warning">
              <div className="fy-pm-notice-row">
                <span>
                  有 {snapshot.cleanupPending}{" "}
                  项清理还没完成。工作台已停用相关记忆，外部软件可能仍会读取未清理的文件。
                </span>
                <Button disabled={writesLocked} onClick={onRetryCleanup}>
                  重试清理
                </Button>
              </div>
              {snapshot.cleanupTargets ? (
                <ul
                  className="fy-pm-cleanup-list"
                  aria-label="规则文件清理进度"
                >
                  {snapshot.cleanupTargets.map((target, index) => (
                    <li key={`${target.targetId}:${String(index)}`}>
                      {target.folder} / {target.filename}（
                      {target.targetId.slice(0, 8)}） ·{" "}
                      {
                        {
                          cleared: "已清理",
                          offline: "暂时无法读取，请接回目录",
                          changed: "未能核对，请检查文件是否被修改",
                          unverified: "等待核对",
                        }[target.status]
                      }
                    </li>
                  ))}
                </ul>
              ) : null}
            </InlineNotice>
          ) : null}
        </div>
      ) : null}

      <Dialog
        open={visible && createOpen !== null}
        originRef={createOriginRef}
        size="comfortable"
        dismissible={!isBusy}
        onOpenChange={(next) => {
          if (!next && !isBusy) onCloseCreate();
        }}
        title="新增记忆"
        description="先记录到当前项目的待审收件箱，核对生效范围与授权软件后再确认启用。"
      >
        {createOpen ? (
          <CreateCaptureForm
            key={createSessionKey}
            projectName={projectName}
            validScope={validScope}
            projectLoading={projectLoading}
            snapshotReady={snapshot !== null}
            verificationRequired={verificationRequired}
            pending={isBusy}
            serverError={createServerError}
            onRetryProject={onRetryProject}
            onCancel={onCloseCreate}
            onSubmit={onSubmitCapture}
          />
        ) : null}
      </Dialog>

      <ConfirmCaptureDialog
        capture={visible ? confirmTarget : null}
        existingRuleKeys={existingRuleKeys}
        pending={isBusy}
        serverError={confirmServerError}
        originRef={dialogOriginRef}
        onCancel={onCloseConfirm}
        onConfirm={onConfirmCapture}
      />

      <NarrowAgentsDialog
        item={visible ? narrowTarget : null}
        pending={isBusy}
        originRef={dialogOriginRef}
        onCancel={onCloseNarrow}
        onConfirm={onNarrowAgents}
      />

      <ConfirmDialog
        open={visible && withdrawTarget !== null}
        originRef={dialogOriginRef}
        pending={isBusy}
        danger
        title="撤回这条记忆？"
        description="撤回后工作台将停止使用、清理本地记录，并尝试自动清理已关联规则文件中的该项受管区段（若文件断开或被手改会持续提示待清理）。撤回不会删除已发送到外部软件的历史记录。"
        confirmLabel="确认撤回"
        onCancel={onCloseWithdraw}
        onConfirm={onWithdrawConfirm}
      >
        {withdrawTarget ? (
          <p className="fy-wm-excerpt">
            {excerptUnicode(withdrawTarget.text, 140)}
          </p>
        ) : null}
      </ConfirmDialog>

      <RulesSyncDialog
        preview={validRulesPreview ? validRulesPreview.preview : null}
        pending={isBusy}
        canRetryPreview={!writesLocked}
        originRef={dialogOriginRef}
        onCancel={onCloseRulesPreview}
        onConfirm={onConfirmRules}
        onRetryPreview={onRetryRulesPreview}
      />
    </>
  );
}
