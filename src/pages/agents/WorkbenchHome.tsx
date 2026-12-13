import { lazy, Suspense, useState } from "react";
import { useNavigate } from "react-router-dom";
import {
  useActiveProject,
  usePublishProject,
} from "../../shared/features/active-project";
import {
  ProjectTaskScope,
  useFeatures,
  useProjectEditing,
} from "../../shared/features/provider";
import {
  useAgentCatalog,
  useFirstUseGuideState,
} from "../../shared/features/queries";
import { useFrontendReady } from "../../shared/platform/useFrontendReady";
import { PersistentSurface } from "../../shared/ui/PersistentSurface";
import { usePersistentSearchParams } from "../../shared/ui/usePersistentSearchParams";
import { EmptyState, Spinner } from "../../shared/ui/primitives";
import { Button } from "../../shared/ui/Button";
import { FirstUseGuide } from "./FirstUseGuide";

const ProjectHome = lazy(async () => ({
  default: (await import("./project-home")).ProjectHome,
}));

export function WorkbenchHome() {
  const { visible, searchParams } = usePersistentSearchParams();
  const view = searchParams.get("view");
  const navigate = useNavigate();
  const editing = useProjectEditing();
  const { ports } = useFeatures();
  const guide = useFirstUseGuideState();
  const task =
    view === "task" || (view !== "projects" && guide.data === "pending");
  const waiting = view !== "task" && view !== "projects" && guide.isPending;
  const project = useActiveProject(visible && task);
  const publish = usePublishProject();
  const catalog = useAgentCatalog(visible && (task || waiting));
  const [started, setStarted] = useState(false);
  if (task && !started) setStarted(true);
  const [visited, setVisited] = useState(false);
  if (!waiting && !task && !visited) setVisited(true);
  useFrontendReady(!waiting && (!task || !catalog.isPending));
  return (
    <div data-testid="workbench-home" className="fy-workbench-home">
      {waiting && <Spinner label="正在读取工作台" />}
      {visited && (
        <PersistentSurface active={!task && !waiting}>
          <Suspense fallback={<Spinner label="正在读取项目" />}>
            <ProjectHome
              protectDraft={editing}
              port={ports.projectHome}
              active={visible && !task && !waiting}
              onView={publish}
              onSeatSettings={(agentId) =>
                navigate(
                  "/connections/software?target=" +
                    encodeURIComponent(agentId) +
                    "&section=models",
                )
              }
            />
          </Suspense>
        </PersistentSurface>
      )}
      {started && (
        <PersistentSurface active={task && !waiting}>
          {catalog.isPending || project.isPending ? (
            <Spinner label="正在读取本机环境" />
          ) : !catalog.data?.agents.length ? (
            <EmptyState
              title="暂时无法读取软件列表"
              description="请检查本机配置后重试。"
              actions={
                <Button onClick={() => void catalog.refetch()}>重试</Button>
              }
            />
          ) : (
            <ProjectTaskScope
              key={project.data?.scope ?? "unbound"}
              scope={project.data?.scope ?? null}
            >
              <FirstUseGuide
                inWorkbench
                revisit={guide.data === "dismissed"}
                entries={catalog.data.agents}
                onConfigure={({ agentId, intent }) => {
                  const params =
                    intent === "keep"
                      ? new URLSearchParams({
                          target: agentId,
                          section: "models",
                          intent,
                        })
                      : new URLSearchParams({ setup: agentId });
                  navigate("/connections/software?" + params.toString());
                }}
              />
            </ProjectTaskScope>
          )}
        </PersistentSurface>
      )}
    </div>
  );
}
