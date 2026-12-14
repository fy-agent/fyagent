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

const FirstUseGuide = lazy(async () => ({
  default: (await import("./FirstUseGuide")).FirstUseGuide,
}));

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
  const [review, setReview] = useState<{
    id: string;
    kind: "task" | "rewrite";
    scope: string;
  } | null>(null);
  const openReview = (id: string, kind: "task" | "rewrite") => {
    if (!project.data?.scope) return;
    setReview({ id, kind, scope: project.data.scope });
    navigate("/workbench?view=task");
  };
  const catalog = useAgentCatalog(visible && (task || waiting));
  const [started, setStarted] = useState(false);
  if (task && !started) setStarted(true);
  const [visited, setVisited] = useState(false);
  if (!waiting && !task && !visited) setVisited(true);
  // The project and task pages signal their own first usable commit.
  // Only the retry controls are ready here, never the loading placeholders.
  useFrontendReady(
    task &&
      !catalog.isPending &&
      !project.isPending &&
      (project.isError || !catalog.data?.agents.length),
  );
  return (
    <div data-testid="workbench-home" className="fy-workbench-home">
      {waiting && <Spinner label="正在读取工作台" />}
      {visited && (
        <PersistentSurface active={!task && !waiting}>
          <Suspense fallback={<Spinner label="正在读取项目" />}>
            <ProjectHome
              protectDraft={editing}
              port={ports.projectHome}
              handoff={ports.workbenchHandoff}
              active={visible && !task && !waiting}
              onView={publish}
              onReviewTask={(id) => openReview(id, "task")}
              onReviewRewrite={(id) => openReview(id, "rewrite")}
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
          ) : project.isError ? (
            <EmptyState
              title="暂时无法读取当前项目"
              description="请重试，或到项目页重新选择。"
              actions={
                <Button onClick={() => void project.refetch()}>
                  重新读取项目
                </Button>
              }
            />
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
              <Suspense fallback={<Spinner label="正在读取本机环境" />}>
                <FirstUseGuide
                  inWorkbench
                  reviewTarget={
                    review && review.scope === project.data?.scope
                      ? review
                      : null
                  }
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
              </Suspense>
            </ProjectTaskScope>
          )}
        </PersistentSurface>
      )}
    </div>
  );
}
