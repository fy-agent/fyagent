import { useRef, type ReactNode, type RefObject } from "react";

import { Button } from "../../shared/ui/Button";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { Spinner } from "../../shared/ui/primitives";

function directoryPrimaryActionLabel(action: "install" | "update"): string {
  return action === "install" ? "安装" : "更新";
}

function StatusSlot({ label }: { label: string }) {
  return (
    <span className="fy-agent-directory-lifecycle-status" role="status">
      <Spinner label={label} />
      {label}
    </span>
  );
}

function SelectTargetButton({
  originRef,
  returnRef,
  emphasizePrimary,
  onClick,
}: {
  originRef?: DialogOriginRef;
  returnRef: RefObject<HTMLElement>;
  emphasizePrimary?: boolean;
  onClick: () => void;
}) {
  return (
    <Button
      className={emphasizePrimary ? "fy-control-button-primary" : undefined}
      dialogOriginRef={originRef}
      dialogReturnRef={returnRef}
      onClick={onClick}
    >
      选择安装目标
    </Button>
  );
}

export type AgentLifecycleActionSlotView =
  | { kind: "status"; label: string; onCancel?: () => void }
  | { kind: "primary"; action: "install" | "update"; onClick: () => void }
  | { kind: "retry"; onClick: () => void }
  | { kind: "select_target"; onClick: () => void; originRef?: DialogOriginRef }
  | { kind: "empty" };

export function AgentLifecycleActionSlot({
  view,
  emphasizePrimary = false,
}: {
  view: AgentLifecycleActionSlotView;
  emphasizePrimary?: boolean;
}): ReactNode {
  const hostRef = useRef<HTMLDivElement>(null);
  if (view.kind === "empty") return null;
  const primaryClass = emphasizePrimary
    ? "fy-control-button-primary"
    : undefined;
  return (
    <div ref={hostRef} className="fy-agent-directory-lifecycle-host">
      {view.kind === "status" ? (
        <>
          <StatusSlot label={view.label} />
          {view.onCancel ? <Button onClick={view.onCancel}>取消</Button> : null}
        </>
      ) : view.kind === "primary" ? (
        <Button className={primaryClass} onClick={view.onClick}>
          {directoryPrimaryActionLabel(view.action)}
        </Button>
      ) : view.kind === "retry" ? (
        <Button className={primaryClass} onClick={view.onClick}>
          重试
        </Button>
      ) : (
        <SelectTargetButton
          originRef={view.originRef}
          returnRef={hostRef}
          emphasizePrimary={emphasizePrimary}
          onClick={view.onClick}
        />
      )}
    </div>
  );
}
