import { lazy, Suspense, useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";

import { useActiveProject } from "../../shared/features/active-project";
import { ProjectTaskScope } from "../../shared/features/provider";
import { PRODUCT_DIRECTORY } from "../../shared/features/directory";
import { appendAgentReturnToPath } from "../../shared/features/agent-navigation";
import {
  useAgentCatalog,
  useFirstUseGuideState,
} from "../../shared/features/queries";
import { useFrontendReady } from "../../shared/platform/useFrontendReady";
import { usePersistentSearchParams } from "../../shared/ui/usePersistentSearchParams";
import { Button } from "../../shared/ui/Button";
import { EmptyState, InlineNotice, Spinner } from "../../shared/ui/primitives";

import { AgentConfiguration } from "./AgentConfiguration";
import { AgentDirectory } from "./AgentDirectory";
import { AGENT_SECTION_IDS, type AgentSection } from "./agentSections";
import { SelectionRewriteDrawer } from "./first-use/SelectionRewriteDrawer";
import {
  observeAgentDirectoryRow,
  useAgentDirectoryScan,
} from "./useAgentDirectoryScan";
import "./Page.css";

const FirstUseGuide = lazy(() =>
  import("./FirstUseGuide").then((module) => ({
    default: module.FirstUseGuide,
  })),
);

function agentSection(value: string | null): AgentSection | null {
  return AGENT_SECTION_IDS.find((section) => section === value) ?? null;
}

export function AgentsPage() {
  const navigate = useNavigate();
  const { visible, searchParams, setSearchParams } =
    usePersistentSearchParams();
  const catalogQuery = useAgentCatalog();
  const entries = catalogQuery.data?.agents ?? [];
  const rawTarget = searchParams.get("target");
  const rawSection = searchParams.get("section");
  const setupEntry = PRODUCT_DIRECTORY.find(
    (entry) => entry.agentId === searchParams.get("setup"),
  );
  const directoryEntry = PRODUCT_DIRECTORY.find(
    (entry) => entry.agentId === rawTarget,
  );
  const requestedSection = agentSection(rawSection);
  const section = requestedSection ?? "models";
  const catalogEntry = directoryEntry
    ? entries.find((entry) => entry.id === directoryEntry.agentId)
    : undefined;
  const showDirectory = !directoryEntry;
  const guideQuery = useFirstUseGuideState(showDirectory);
  const guideLoading = showDirectory && guideQuery.isPending;
  const showGuide =
    showDirectory && !setupEntry && guideQuery.data === "pending";
  const headingRef = useRef<HTMLHeadingElement>(null);
  const rewriteOriginRef = useRef<HTMLElement | null>(null);
  const guideWasShown = useRef(false);
  const [rewriteOpen, setRewriteOpen] = useState(false);
  const project = useActiveProject(visible && (showGuide || rewriteOpen));
  const scope = project.data?.scope ?? null;
  useFrontendReady(
    !catalogQuery.isPending &&
      !guideLoading &&
      (!showGuide || entries.length === 0),
  );
  const scanController = useAgentDirectoryScan({
    autoStart: true,
    active: visible && !guideLoading && !showGuide,
  });

  useEffect(() => {
    if (!visible || !showDirectory) return;
    if (showGuide) {
      guideWasShown.current = true;
    } else if (
      !guideLoading &&
      !catalogQuery.isPending &&
      guideWasShown.current
    ) {
      guideWasShown.current = false;
      headingRef.current?.focus({ preventScroll: true });
    }
  }, [catalogQuery.isPending, guideLoading, showDirectory, showGuide, visible]);

  useEffect(() => {
    if (!visible) return;
    if (!rawTarget) {
      if (rawSection) setSearchParams({}, { replace: true });
      return;
    }
    if (!directoryEntry) {
      setSearchParams({}, { replace: true });
      return;
    }
    if (!requestedSection) {
      setSearchParams(
        { target: directoryEntry.agentId, section: "models" },
        { replace: true },
      );
    }
  }, [
    directoryEntry,
    rawSection,
    rawTarget,
    requestedSection,
    setSearchParams,
    visible,
  ]);

  if ((!visible || showGuide || !showDirectory || setupEntry) && rewriteOpen) {
    setRewriteOpen(false);
  }

  const returnToDirectory = () => {
    setSearchParams({});
  };

  return (
    <div
      className="fy-feature-page fy-agents-page"
      data-testid="agents-page"
      data-view={
        showGuide ? "guide" : showDirectory ? "directory" : "configuration"
      }
      aria-label="AI 软件配置"
    >
      {catalogQuery.error && catalogQuery.data !== undefined ? (
        <InlineNotice tone="warning">
          暂时无法刷新 Agent 目录，正在显示已加载内容。
        </InlineNotice>
      ) : null}

      {catalogQuery.isPending || guideLoading ? (
        <EmptyState title="正在加载 Agent 目录">
          <Spinner label="正在加载 Agent 目录" />
        </EmptyState>
      ) : catalogQuery.isError && catalogQuery.data === undefined ? (
        <EmptyState
          title="无法加载 Agent 目录"
          description="暂时无法获取应用信息，请重试。"
          actions={
            <Button onClick={() => void catalogQuery.refetch()}>重试</Button>
          }
        />
      ) : entries.length === 0 ? (
        <EmptyState
          title="Agent 目录暂不可用"
          description="暂时没有可显示的应用，请重试。"
          actions={
            <Button onClick={() => void catalogQuery.refetch()}>重试</Button>
          }
        />
      ) : directoryEntry && !catalogEntry ? (
        <EmptyState
          title="无法恢复 Agent 配置"
          description="当前目录没有这个 Agent，请返回软件目录后重试。"
          actions={<Button onClick={returnToDirectory}>返回目录</Button>}
        />
      ) : showGuide ? (
        <Suspense
          fallback={
            <EmptyState title="正在加载引导">
              <Spinner label="正在加载引导" />
            </EmptyState>
          }
        >
          {project.isPending ? (
            <Spinner label="正在读取本机环境" />
          ) : (
            <ProjectTaskScope key={scope ?? "unbound"} scope={scope}>
              <FirstUseGuide
                entries={entries}
                onConfigure={({ agentId, intent }) =>
                  setSearchParams(
                    intent === "keep"
                      ? { target: agentId, section: "models", intent: "keep" }
                      : { setup: agentId },
                  )
                }
              />
            </ProjectTaskScope>
          )}
        </Suspense>
      ) : showDirectory ? (
        <>
          <AgentDirectory
            headingRef={headingRef}
            entries={entries}
            scanController={scanController}
            selectedAgentId={setupEntry?.agentId}
            onBack={setupEntry ? returnToDirectory : undefined}
            onConfigure={(agentId) => {
              if (setupEntry?.agentId === agentId) {
                navigate(
                  appendAgentReturnToPath(
                    `/models?target=${encodeURIComponent(setupEntry.modelTarget)}`,
                    { agentId, section: "models" },
                  ),
                );
                return;
              }
              setSearchParams({ target: agentId, section: "models" });
            }}
          />
          {!setupEntry ? (
            <section
              className="fy-agent-directory"
              aria-label="独立划词改写入口"
            >
              <div className="fy-agent-directory-header">
                <div className="fy-agent-directory-title-group">
                  <p>需要润色局部文字时，可手动打开独立的划词改写编辑器。</p>
                </div>
                <Button
                  disabled={!visible}
                  onClick={(event) => {
                    rewriteOriginRef.current = event.currentTarget;
                    setRewriteOpen(true);
                  }}
                >
                  划词改写
                </Button>
              </div>
            </section>
          ) : null}
          {rewriteOpen && project.isPending ? (
            <Spinner label="正在读取本机环境" />
          ) : (
            <ProjectTaskScope key={scope ?? "unbound"} scope={scope}>
              <SelectionRewriteDrawer
                open={rewriteOpen}
                onOpenChange={setRewriteOpen}
                originRef={rewriteOriginRef}
              />
            </ProjectTaskScope>
          )}
        </>
      ) : catalogEntry && directoryEntry ? (
        <AgentConfiguration
          key={directoryEntry.agentId}
          entry={directoryEntry}
          catalogEntry={catalogEntry}
          installReadiness={
            scanController.state.results[directoryEntry.agentId]
          }
          installObservation={observeAgentDirectoryRow(
            directoryEntry.agentId,
            scanController.state,
          )}
          section={section}
          keepingCurrent={searchParams.get("intent") === "keep"}
          onBack={returnToDirectory}
          onSectionChange={(nextSection) =>
            setSearchParams({
              target: directoryEntry.agentId,
              section: nextSection,
            })
          }
        />
      ) : null}
    </div>
  );
}
