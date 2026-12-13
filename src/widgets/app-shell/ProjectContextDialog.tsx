import { Link, useInRouterContext } from "react-router-dom";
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
  const canNavigate = useInRouterContext();
  const closeRef = useRef<HTMLButtonElement>(null);
  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      originRef={originRef}
      initialFocusRef={closeRef}
      title="当前工作区范围"
      description="在工作台的「项目」中查看或切换项目。"
      actions={
        <>
          {canNavigate && (
            <Link
              to="/workbench?view=projects"
              onClick={() => onOpenChange(false)}
            >
              管理项目
            </Link>
          )}
          <Button ref={closeRef} onClick={() => onOpenChange(false)}>
            关闭
          </Button>
        </>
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
