import { useRef, useState } from "react";
import { WorkbenchHandoff, type WorkbenchHandoffPort } from "../handoff";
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
  disabled?: boolean;
  onClose: () => void;
  onSeatSettings?: (agentId: AgentCatalogId) => void;
  handoff?: { scope: string; port: WorkbenchHandoffPort };
  onHandoff?: (projectId: string, seatId: string) => void;
}

export function SeatDrawer({
  projectId,
  seat,
  originRef,
  disabled = false,
  onClose,
  onSeatSettings,
  handoff,
  onHandoff,
}: SeatDrawerProps) {
  const softwareName = seat ? agentDisplayName(seat.agentId) : "";
  const displayName = seat ? seat.label?.trim() || softwareName : "";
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
              disabled={disabled || !onSeatSettings}
              title={`进入 ${softwareName} 通用软件设置`}
              onClick={() => onSeatSettings?.(seat.agentId)}
            >
              打开通用软件设置
            </Button>
            {handoff ? (
              <HandoffAction
                key={handoff.scope}
                {...handoff}
                disabled={disabled}
              />
            ) : (
              <Button
                className="fy-control-button-primary"
                disabled={disabled || !onHandoff}
                onClick={() => onHandoff?.(projectId, seat.id)}
              >
                检查会话交接
              </Button>
            )}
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
            “打开通用软件设置”仅进入 {softwareName}{" "}
            通用软件设置，不单独修改本项目席位；“检查会话交接”仅发起交接前检查，不会直接发送内容或标记为已完成。
          </InlineNotice>
        </div>
      ) : null}
    </Dialog>
  );
}

function HandoffAction({
  scope,
  port,
  disabled,
}: {
  scope: string;
  port: WorkbenchHandoffPort;
  disabled: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [preparing, setPreparing] = useState(false);
  const origin = useRef<HTMLButtonElement>(null);
  return (
    <>
      <Button
        ref={origin}
        className="fy-control-button-primary"
        disabled={disabled}
        onClick={() => setOpen(true)}
      >
        检查会话交接
      </Button>
      <Dialog
        open={open}
        dismissible={!preparing}
        onEscapeKeyDown={(event) => {
          if (preparing) event.preventDefault();
        }}
        onOpenChange={(next) => {
          if (!preparing) setOpen(next);
        }}
        size="wide"
        title="检查会话交接"
        originRef={origin}
      >
        {open && (
          <WorkbenchHandoff
            scope={scope}
            active={!disabled}
            port={port}
            onPreparingChange={setPreparing}
          />
        )}
      </Dialog>
    </>
  );
}
