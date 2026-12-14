import { useRef, useState } from "react";

import {
  resolveWorkbenchRulesDecision,
  type WorkbenchRulesDecision,
  type WorkbenchRulesPreview,
  type WorkbenchRulesPreviewStatus,
} from "../../../shared/features/workbench-rules";
import { Button } from "../../../shared/ui/Button";
import { Checkbox } from "../../../shared/ui/Checkbox";
import { Dialog } from "../../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../../shared/ui/dialogOrigin";
import { Badge, InlineNotice } from "../../../shared/ui/primitives";

export interface RulesSyncDialogProps {
  readonly preview: WorkbenchRulesPreview | null;
  readonly pending: boolean;
  readonly canRetryPreview: boolean;
  readonly originRef: DialogOriginRef;
  readonly onCancel: () => void;
  readonly onConfirm: (decision: WorkbenchRulesDecision) => void;
  readonly onRetryPreview: () => void;
}

interface StatusPresentation {
  readonly badgeLabel: string;
  readonly badgeTone: "accent" | "warning" | "ok" | "danger";
  readonly description: (folder: string, filename: string) => string;
  readonly currentHeading: string;
  readonly proposedHeading: string;
  readonly confirmLabel: string | null;
  readonly ackLabel: ((folder: string, filename: string) => string) | null;
}

const STATUS_PRESENTATION: Record<
  WorkbenchRulesPreviewStatus,
  StatusPresentation
> = {
  bind: {
    badgeLabel: "新建受管区段",
    badgeTone: "accent",
    description: (folder, filename) =>
      `将在文件夹「${folder}」的 ${filename} 中新增唯一受管区段，不会改动你手写的其他内容。`,
    currentHeading: "当前受管区段全文",
    proposedHeading: "建议全文",
    confirmLabel: "确认绑定并写入",
    ackLabel: (folder, filename) =>
      `我已核对「${folder}」归属当前项目与 ${filename} 建议全文，了解文件可被外部软件读取，确认绑定并写入。`,
  },
  adopt: {
    badgeLabel: "接管并绑定受管区段",
    badgeTone: "warning",
    description: (folder, filename) =>
      `文件夹「${folder}」的 ${filename} 已存在受管区段。每个文件只保留一个受管区段，确认后将替换并绑定为当前记忆。`,
    currentHeading: "当前受管区段全文",
    proposedHeading: "建议替换全文",
    confirmLabel: "确认接管并写入",
    ackLabel: (folder, filename) =>
      `我已核对「${folder}」归属当前项目并对比 ${filename} 当前与建议全文，了解文件可被外部软件读取，确认接管并替换该受管区段。`,
  },
  update: {
    badgeLabel: "更新受管区段",
    badgeTone: "accent",
    description: (folder, filename) =>
      `将用下方建议全文替换文件夹「${folder}」的 ${filename} 中唯一的受管区段，不会改动你手写的其他内容。`,
    currentHeading: "当前受管区段全文",
    proposedHeading: "建议更新全文",
    confirmLabel: "确认更新同步",
    ackLabel: (folder, filename) =>
      `我已核对「${folder}」归属当前项目并对比 ${filename} 当前与建议全文，了解文件可被外部软件读取，确认更新该受管区段。`,
  },
  unchanged: {
    badgeLabel: "内容一致",
    badgeTone: "ok",
    description: (folder, filename) =>
      `文件夹「${folder}」的 ${filename} 受管区段与当前记忆一致，确认后将完成核实同步，不会改动你手写的其他内容。`,
    currentHeading: "当前受管区段全文",
    proposedHeading: "建议全文",
    confirmLabel: "确认核实同步",
    ackLabel: (folder, filename) =>
      `我已核对「${folder}」归属当前项目与 ${filename} 受管区段全文，了解文件可被外部软件读取，确认完成同步。`,
  },
  import: {
    badgeLabel: "发现文件变更（仅导入待审）",
    badgeTone: "warning",
    description: (folder, filename) =>
      `文件夹「${folder}」的 ${filename} 受管区段在外部有改动。本次仅导入该受管区段到本项目待审收件箱，不会覆盖文件。`,
    currentHeading: "当前受管区段全文（将导入待审）",
    proposedHeading: "当前记忆建议全文（仅供参考，不会覆盖文件）",
    confirmLabel: "确认导入到待审",
    ackLabel: (folder, filename) =>
      `我已核对「${folder}」归属当前项目与 ${filename} 当前受管区段全文，确认仅导入到待审收件箱（不会覆盖文件）。`,
  },
  conflict: {
    badgeLabel: "检测到冲突（只读停写）",
    badgeTone: "danger",
    description: (folder, filename) =>
      `文件夹「${folder}」的 ${filename} 受管区段存在冲突，已只读停写。请先在文件中改好后再重新预览。`,
    currentHeading: "当前受管区段全文（只读）",
    proposedHeading: "建议全文（只读参考）",
    confirmLabel: null,
    ackLabel: null,
  },
};

export function RulesSyncDialog({
  preview,
  pending,
  canRetryPreview,
  originRef,
  onCancel,
  onConfirm,
  onRetryPreview,
}: RulesSyncDialogProps) {
  const cancelButtonRef = useRef<HTMLButtonElement>(null);
  const [ackToken, setAckToken] = useState<string | null>(null);

  const acknowledged = preview !== null && ackToken === preview.token;
  const decision = preview
    ? resolveWorkbenchRulesDecision(preview.status)
    : null;
  const presentation = preview ? STATUS_PRESENTATION[preview.status] : null;

  const handleCancel = () => {
    if (pending) return;
    setAckToken(null);
    onCancel();
  };

  const handleConfirmClick = () => {
    if (!preview || !decision || !acknowledged || pending) return;
    onConfirm(decision);
  };

  return (
    <Dialog
      open={preview !== null}
      originRef={originRef}
      size="wide"
      initialFocusRef={cancelButtonRef}
      dismissible={!pending}
      onOpenChange={(next) => {
        if (!next && !pending) handleCancel();
      }}
      title={
        preview ? `规则文件同步预览 · ${preview.filename}` : "规则文件同步预览"
      }
      description={
        preview && presentation
          ? presentation.description(preview.folder, preview.filename)
          : undefined
      }
      actions={
        preview && presentation ? (
          decision === null ? (
            <>
              <Button
                ref={cancelButtonRef}
                onClick={handleCancel}
                disabled={pending}
              >
                关闭
              </Button>
              <Button
                className="fy-control-button-primary"
                onClick={() => {
                  setAckToken(null);
                  onRetryPreview();
                }}
                disabled={pending || !canRetryPreview}
              >
                {pending ? "重新预览中…" : "重新预览"}
              </Button>
            </>
          ) : (
            <>
              <Button
                ref={cancelButtonRef}
                onClick={handleCancel}
                disabled={pending}
              >
                取消
              </Button>
              <Button
                className="fy-control-button-primary"
                disabled={pending || !acknowledged}
                onClick={handleConfirmClick}
              >
                {pending
                  ? "提交中…"
                  : (presentation.confirmLabel ?? "确认继续")}
              </Button>
            </>
          )
        ) : undefined
      }
    >
      {preview && presentation ? (
        <div
          key={`${preview.scope}:${preview.token}`}
          className="fy-wm-rules-dialog"
        >
          <div className="fy-wm-badges">
            <Badge tone="neutral">文件夹：{preview.folder}</Badge>
            <Badge tone="accent">{preview.filename}</Badge>
            <Badge tone={presentation.badgeTone}>
              {presentation.badgeLabel}
            </Badge>
          </div>

          {preview.status === "conflict" ? (
            <InlineNotice tone="error">
              检测到受管区段冲突，已只读停写且不可提交。请先改好{" "}
              {preview.filename} 并保存，再点击「重新预览」核对。
            </InlineNotice>
          ) : preview.status === "import" ? (
            <InlineNotice tone="warning">
              本次仅导入受管区段到本项目待审收件箱，不会覆盖或修改{" "}
              {preview.filename}；审核确认前该内容不会自动生效。
            </InlineNotice>
          ) : preview.status === "adopt" ? (
            <InlineNotice tone="warning">
              该文件已有未绑定的受管区段；每个文件只保留一个受管区段，确认后将用建议全文替换现有受管区段。
            </InlineNotice>
          ) : null}

          <div className="fy-wm-rules-compare">
            <section className="fy-wm-rules-pane">
              <div className="fy-wm-field-header">
                <h3 className="fy-wm-label">{presentation.currentHeading}</h3>
                {preview.current !== null ? (
                  <span className="fy-wm-counter">
                    {preview.current.length} 字符
                  </span>
                ) : null}
              </div>
              {preview.current === null ? (
                <p className="fy-wm-rules-empty">
                  当前文件中尚无受管区段，确认后将新增下方建议全文对应的唯一受管区段。
                </p>
              ) : (
                <pre
                  className="fy-wm-rules-code"
                  tabIndex={0}
                  aria-label="当前受管区段全文"
                >
                  {preview.current}
                </pre>
              )}
            </section>

            <section className="fy-wm-rules-pane">
              <div className="fy-wm-field-header">
                <h3 className="fy-wm-label">{presentation.proposedHeading}</h3>
                <span className="fy-wm-counter">
                  {preview.proposed.length} 字符
                </span>
              </div>
              <pre
                className="fy-wm-rules-code"
                tabIndex={0}
                aria-label="建议全文"
              >
                {preview.proposed}
              </pre>
            </section>
          </div>

          <section
            className="fy-wm-rules-disclosures"
            aria-label="同步边界说明"
          >
            <h3 className="fy-wm-label">同步与清理说明</h3>
            <ul className="fy-wm-rules-list">
              <li>
                每个文件只保留一个受管区段，仅操作受管区段，不会改动你在文件中手写的其他内容。
              </li>
              <li>
                项目归属须自行确认：请核对文件夹「{preview.folder}
                」确实属于当前项目，避免写入其他仓库。
              </li>
              <li>
                该规则文件位于项目目录中，可被外部软件或协作者读取，请勿同步密钥、口令或隐私信息。
              </li>
              <li>
                后续撤回、缩小授权或暂停该记忆时，工作台将尝试自动清理该项受管区段；若文件已断开或被手改，会持续提示待清理。
              </li>
            </ul>
          </section>

          {decision !== null && presentation.ackLabel ? (
            <fieldset className="fy-wm-fieldset fy-wm-rules-confirm-box">
              <legend className="fy-wm-label">二次确认</legend>
              <label className="fy-wm-agent-option">
                <Checkbox
                  checked={acknowledged}
                  disabled={pending}
                  aria-label={presentation.ackLabel(
                    preview.folder,
                    preview.filename,
                  )}
                  onCheckedChange={(checked) =>
                    setAckToken(checked ? preview.token : null)
                  }
                />
                <span>
                  {presentation.ackLabel(preview.folder, preview.filename)}
                </span>
              </label>
            </fieldset>
          ) : null}
        </div>
      ) : null}
    </Dialog>
  );
}
