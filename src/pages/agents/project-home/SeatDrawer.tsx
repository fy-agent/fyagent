import { getAgentBrand } from "../../../shared/assets/agents";
import type { AgentCatalogId } from "../../../shared/features/directory";
import {
  agentDisplayName,
  formatLocalDateTime,
  PROJECT_SEAT_STATUS_META,
  type ProjectSeat,
} from "../../../shared/features/project-home";
import { Button } from "../../../shared/ui/Button";
import { BrandIconFrame } from "../../../shared/ui/catalog";
import { Dialog } from "../../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../../shared/ui/dialogOrigin";
import { Badge, InlineNotice } from "../../../shared/ui/primitives";

export interface SeatDrawerProps {
  projectId: string | null;
  seat: ProjectSeat | null;
  originRef: DialogOriginRef | undefined;
  onClose: () => void;
  onSeatSettings?: (agentId: AgentCatalogId) => void;
  onHandoff?: (projectId: string, seatId: string) => void;
}

export function SeatDrawer({
  projectId,
  seat,
  originRef,
  onClose,
  onSeatSettings,
  onHandoff,
}: SeatDrawerProps) {
  const displayName = seat
    ? seat.label?.trim() || agentDisplayName(seat.agentId)
    : "";
  const statusMeta = seat ? PROJECT_SEAT_STATUS_META[seat.status] : null;
  const pendingCount = seat?.pendingCount ?? 0;

  return (
    <Dialog
      open={seat !== null}
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
      title={seat ? `${displayName} 席位详情` : "席位详情"}
      description="原地查看当前软件席位的模型、计费身份、记忆范围与待确认状态。"
      presentation="drawer"
      size="comfortable"
      originRef={originRef}
      presentationKey={seat?.id}
      actions={
        seat && projectId ? (
          <div className="fy-project-home-drawer-actions">
            <Button
              disabled={!onSeatSettings}
              onClick={() => onSeatSettings?.(seat.agentId)}
            >
              调整席位设置
            </Button>
            <Button
              className="fy-control-button-primary"
              disabled={!onHandoff}
              onClick={() => onHandoff?.(projectId, seat.id)}
            >
              检查会话交接
            </Button>
            <Button onClick={onClose}>关闭</Button>
          </div>
        ) : undefined
      }
    >
      {seat && statusMeta ? (
        <div className="fy-project-home-drawer-body">
          <div className="fy-project-home-drawer-head">
            <BrandIconFrame asset={getAgentBrand(seat.agentId)} size="list" />
            <div className="fy-project-home-seat-title">
              <strong>{displayName}</strong>
              <span className="fy-project-home-muted">
                最近更新：{formatLocalDateTime(seat.updatedAtMs)}
              </span>
            </div>
            <Badge tone={statusMeta.tone}>{statusMeta.label}</Badge>
          </div>

          <dl className="fy-project-home-dl">
            <div className="fy-project-home-dl-row">
              <dt>模型</dt>
              <dd>{seat.modelLabel?.trim() || "未配置"}</dd>
            </div>
            <div className="fy-project-home-dl-row">
              <dt>计费身份</dt>
              <dd>{seat.billingIdentity?.trim() || "未确认"}</dd>
            </div>
            <div className="fy-project-home-dl-row">
              <dt>记忆范围</dt>
              <dd>{seat.memoryScope?.trim() || "未配置"}</dd>
            </div>
            <div className="fy-project-home-dl-row">
              <dt>待确认事项</dt>
              <dd>
                {pendingCount > 0 ? `${pendingCount} 项待确认` : "无待确认"}
              </dd>
            </div>
          </dl>

          <div>
            <p className="fy-project-home-muted">已声明能力</p>
            {seat.capabilities && seat.capabilities.length > 0 ? (
              <div className="fy-project-home-chips">
                {seat.capabilities.map((capability) => (
                  <Badge key={capability} tone="neutral">
                    {capability}
                  </Badge>
                ))}
              </div>
            ) : (
              <p className="fy-project-home-muted">暂无已声明能力。</p>
            )}
          </div>

          <InlineNotice tone="info">
            点击“检查会话交接”仅发起交接前检查，本页不会直接发送内容，也不会标记为已送达或已完成。
          </InlineNotice>
        </div>
      ) : null}
    </Dialog>
  );
}
