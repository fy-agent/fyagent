import { Button } from "../../ui/Button";
import { Dialog } from "../../ui/Dialog";
import type { DialogOriginRef } from "../../ui/dialogOrigin";
import { UsageQuotaPanel } from "./UsageQuotaPanel";

export interface UsageQuotaDialogProps {
  open: boolean;
  originRef?: DialogOriginRef;
  onOpenChange: (open: boolean) => void;
}

export function UsageQuotaDialog({
  open,
  originRef,
  onOpenChange,
}: UsageQuotaDialogProps) {
  return (
    <Dialog
      open={open}
      size="wide"
      originRef={originRef}
      onOpenChange={onOpenChange}
      title="Token 用量与套餐额度"
      description="汇总本机各 AI 软件的 Token 用量与缓存命中率，并独立查询已配置渠道的剩余额度。"
      actions={<Button onClick={() => onOpenChange(false)}>关闭</Button>}
    >
      <UsageQuotaPanel enabled={open} />
    </Dialog>
  );
}
