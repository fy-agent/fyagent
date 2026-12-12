import { useRef } from "react";

import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { Badge } from "../../shared/ui/primitives";
import type { ProjectContextOption } from "./shellState";

export function ProjectContextDialog({
  open,
  onOpenChange,
  originRef,
  projects,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  originRef: DialogOriginRef;
  projects: readonly ProjectContextOption[];
}) {
  const closeRef = useRef<HTMLButtonElement>(null);
  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      originRef={originRef}
      initialFocusRef={closeRef}
      title="当前工作区范围"
      description="当前管理本机默认环境，后续版本将支持多项目工作区切换。"
      actions={
        <Button ref={closeRef} onClick={() => onOpenChange(false)}>
          关闭
        </Button>
      }
    >
      <div className="fy-project-context-list">
        {projects.map((project) => (
          <div
            key={project.id}
            className="fy-project-context-item"
            data-active={project.active ? "true" : undefined}
          >
            <div className="fy-project-context-head">
              <strong>{project.label}</strong>
              {project.active ? <Badge tone="ok">当前使用</Badge> : null}
            </div>
            <p>{project.summary}</p>
          </div>
        ))}
      </div>
    </Dialog>
  );
}
