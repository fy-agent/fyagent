import type { RefObject } from "react";

import { ChangePlanThreeLineSummary } from "../../shared/features/change-plans-ui/ChangePlanThreeLineSummary";
import "../../shared/features/change-plans-ui/apply-workspace.css";
import type { ChangePlanThreeLineSummaryModel } from "../../shared/features/change-plans-ui/view-model";
import {
  PALETTE_IMPORT_CANONICAL_HOST,
  type PaletteImportDisposition,
  type PaletteImportPreview,
} from "../../shared/features/palette-import";
import { Button } from "../../shared/ui/Button";
import { InlineNotice } from "../../shared/ui/primitives";

const DISPOSITION_LABEL: Record<PaletteImportDisposition, string> = {
  create: "新增 OpenAI 官方来源、保存 API Key 并切换",
  reuse: "优先复用现有完全匹配来源并切换",
  unchanged: "已一致，无需修改",
};

const CREDENTIAL_CHANGE_LABEL: Record<PaletteImportDisposition, string> = {
  create: "将保存剪贴板中的 API Key（已脱敏，不展示明文）",
  reuse: "复用现有完全匹配来源的已存密钥（已脱敏）",
  unchanged: "保持现有密钥不变（已脱敏）",
};

function buildPaletteImportThreeLineSummary(
  preview: PaletteImportPreview,
): ChangePlanThreeLineSummaryModel {
  const affectedValue =
    preview.disposition === "create"
      ? "仅影响本机 Codex 全局设置（将新增来源保存 API Key 并切换为当前配置）。"
      : preview.disposition === "reuse"
        ? "仅影响本机 Codex 全局设置（将优先复用现有完全匹配来源并切换为当前配置）。"
        : "仅影响本机 Codex 全局设置（当前配置与剪贴板内容已一致，无需写入）。";

  const permissionValue =
    preview.disposition === "create"
      ? "仅更新本机 Codex 模型来源并保存该 API Key，无额外工具授权。"
      : preview.disposition === "reuse"
        ? "仅切换本机 Codex 当前模型来源，不保存新密钥，无额外工具授权。"
        : "不写入配置，不保存密钥，无额外工具授权。";

  const adoptionNote =
    preview.disposition === "unchanged"
      ? "当前本机 Codex 配置已一致，本次不会写入任何更改，也未联网试调。"
      : "本次仅在本机脱敏预览，未联网试调；保存仅更新本机 Codex 全局配置，完成后请在实际使用时核对。";

  return {
    adoptionNote,
    rows: [
      {
        key: "affected_software",
        label: "影响哪些软件",
        value: affectedValue,
      },
      {
        key: "permission_scope",
        label: "将开放哪些权限",
        value: permissionValue,
      },
      {
        key: "billing_source",
        label: "将走哪份计费来源",
        value: `目标地址 ${PALETTE_IMPORT_CANONICAL_HOST}，模型 ${preview.model}。后续使用可能由该密钥计费，本次未联网试调。`,
        verificationStatus: "unverified",
      },
    ],
  };
}

export function PaletteImportReview({
  summaryHeadingId,
  preview,
  applying,
  cancelButtonRef,
  dismissButtonRef,
  onCancel,
  onConfirm,
  onDismiss,
}: {
  summaryHeadingId: string;
  preview: PaletteImportPreview;
  applying: boolean;
  cancelButtonRef: RefObject<HTMLButtonElement>;
  dismissButtonRef: RefObject<HTMLButtonElement>;
  onCancel: () => void;
  onConfirm: () => void;
  onDismiss: () => void;
}) {
  const summary = buildPaletteImportThreeLineSummary(preview);
  const unchanged = preview.disposition === "unchanged";
  const confirmLabel =
    preview.disposition === "create"
      ? "确认新增并切换 Codex 配置"
      : "确认复用并切换 Codex 配置";

  return (
    <div
      className="fy-system-safety-body"
      data-testid="palette-import-review"
      data-disposition={preview.disposition}
    >
      <ChangePlanThreeLineSummary
        focusableHeading
        headingId={summaryHeadingId}
        summary={summary}
      />

      <dl className="fy-apply-plan-details" aria-label="脱敏变更详情">
        <div>
          <dt>影响范围</dt>
          <dd>本机 Codex 全局</dd>
        </div>
        <div>
          <dt>处理方式</dt>
          <dd>{DISPOSITION_LABEL[preview.disposition]}</dd>
        </div>
        <div>
          <dt>目标地址</dt>
          <dd>{PALETTE_IMPORT_CANONICAL_HOST}</dd>
        </div>
        <div>
          <dt>目标模型</dt>
          <dd>{preview.model}</dd>
        </div>
        <div>
          <dt>凭据变化</dt>
          <dd>{CREDENTIAL_CHANGE_LABEL[preview.disposition]}</dd>
        </div>
        <div>
          <dt>联网状态</dt>
          <dd>未联网试调</dd>
        </div>
      </dl>

      {unchanged ? (
        <>
          <InlineNotice tone="info">
            当前本机 Codex 配置已与剪贴板内容一致，无需重复保存。
          </InlineNotice>
          <div className="fy-apply-actions">
            <Button ref={dismissButtonRef} tabIndex={0} onClick={onDismiss}>
              收起预览
            </Button>
          </div>
        </>
      ) : (
        <>
          {applying ? (
            <InlineNotice tone="info">
              正在保存本机 Codex 配置，请勿重复操作…
            </InlineNotice>
          ) : null}
          <div className="fy-apply-actions">
            <Button
              ref={cancelButtonRef}
              tabIndex={0}
              disabled={applying}
              onClick={onCancel}
            >
              取消
            </Button>
            <Button
              tabIndex={0}
              className="fy-control-button-primary"
              disabled={applying}
              onClick={onConfirm}
            >
              {applying ? "正在保存…" : confirmLabel}
            </Button>
          </div>
        </>
      )}
    </div>
  );
}
