import { useRef } from "react";

import type { WorkbenchMethodExportPreview } from "../../../shared/features/workbench-methods";
import { Button } from "../../../shared/ui/Button";
import { Dialog } from "../../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../../shared/ui/dialogOrigin";
import { InlineNotice } from "../../../shared/ui/primitives";

export interface ExportReviewDialogProps {
  visible: boolean;
  exportPreview: WorkbenchMethodExportPreview | null;
  busy: boolean;
  originRef: DialogOriginRef;
  onCancel: () => void;
  onConfirm: () => void;
}

export function ExportReviewDialog({
  visible,
  exportPreview,
  busy,
  originRef,
  onCancel,
  onConfirm,
}: ExportReviewDialogProps) {
  const cancelRef = useRef<HTMLButtonElement>(null);

  if (!visible) return null;

  return (
    <Dialog
      open={Boolean(exportPreview)}
      onOpenChange={(open) => {
        if (!open && !busy) {
          onCancel();
        }
      }}
      title="导出前检查分享内容"
      description="下方是实际待导出的离线 JSON 文本，导出不会包含你的运行记录或本机权限绑定。"
      size="wide"
      initialFocusRef={cancelRef}
      originRef={originRef}
      dismissible={!busy}
      actions={
        <div
          className="fy-methods-dialog-actions"
          data-workbench-methods-dialog="true"
        >
          <Button ref={cancelRef} disabled={busy} onClick={onCancel}>
            取消
          </Button>
          <Button
            className="fy-control-button-primary"
            disabled={busy || !exportPreview}
            onClick={onConfirm}
          >
            {busy ? "正在导出…" : "确认导出"}
          </Button>
        </div>
      }
    >
      {exportPreview && (
        <div
          className="fy-methods-export-review"
          data-workbench-methods-dialog="true"
        >
          <InlineNotice tone="warning">
            导出内容可能包含你写入的私密资料、内部流程或个人信息。请逐行核对以下实际待分享内容，确认安全后再点击“确认导出”。
          </InlineNotice>
          <p className="fy-methods-muted">
            {`待导出版本：v${String(exportPreview.revision)}（纯文本离线包）`}
          </p>
          <pre
            className="fy-methods-pre fy-methods-export-json"
            tabIndex={0}
            aria-label="实际待分享 JSON 内容"
          >
            {exportPreview.content}
          </pre>
        </div>
      )}
    </Dialog>
  );
}
