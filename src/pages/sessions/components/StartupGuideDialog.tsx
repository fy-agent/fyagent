import { Dialog } from "../../../shared/ui/Dialog";
import { Button } from "../../../shared/ui/Button";
import type { DialogOriginRef } from "../../../shared/ui/dialogOrigin";
import { PROVIDER_LABELS } from "../../../shared/features/session-migration";
import { getProviderOpenGuide } from "../provider-guides";

export interface StartupGuideDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  providerId: string;
  nativeSessionId?: string;
  originRef: DialogOriginRef | undefined;
}

export function StartupGuideDialog({
  open,
  onOpenChange,
  providerId,
  nativeSessionId,
  originRef,
}: StartupGuideDialogProps) {
  const guide = getProviderOpenGuide(providerId);

  return (
    <Dialog
      open={open}
      originRef={originRef}
      onOpenChange={onOpenChange}
      size="comfortable"
      title="目标软件启动说明"
      description="各客户端启动参数与目标会话格式不同。系统不生成未经验证的可执行伪命令。"
      actions={
        <Button
          className="fy-control-button-primary"
          onClick={() => onOpenChange(false)}
        >
          了解
        </Button>
      }
    >
      <div className="fy-startup-guide-body">
        <div className="fy-guide-info-card">
          <div className="fy-guide-row">
            <span className="fy-guide-label">当前客户端：</span>
            <span className="fy-guide-value">
              {PROVIDER_LABELS[providerId] ?? providerId}
            </span>
          </div>

          <div className="fy-guide-row">
            <span className="fy-guide-label">原生接入方式：</span>
            <span className="fy-guide-value">{guide.channel}</span>
          </div>

          {nativeSessionId && (
            <div className="fy-guide-row">
              <span className="fy-guide-label">目标原生会话 ID：</span>
              <code className="fy-guide-code">{nativeSessionId}</code>
            </div>
          )}

          <div className="fy-guide-desc">{guide.instructions}</div>
        </div>

        <div className="fy-guide-security-notice">
          <strong>安全与边界：</strong>
          系统严格遵循最小权限原则，不接受来自迁移包的任意 shell
          字符串，亦不伪造未核验的自动化续聊。请在目标软件原生界面中验证下一轮对话。
        </div>
      </div>
    </Dialog>
  );
}
