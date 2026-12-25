import { useEffect } from "react";
import { Navigate, useNavigate } from "react-router-dom";
import { PRODUCT_DIRECTORY } from "../../shared/features/directory";
import { useAgentCatalog } from "../../shared/features/queries";
import { useFrontendReady } from "../../shared/platform/useFrontendReady";
import { usePersistentSearchParams } from "../../shared/ui/usePersistentSearchParams";
import { Button } from "../../shared/ui/Button";
import { EmptyState, InlineNotice, Spinner } from "../../shared/ui/primitives";

import { AgentConfiguration } from "./AgentConfiguration";
import { AGENT_SECTION_IDS, type AgentSection } from "./agentSections";
import {
  observeAgentDirectoryRow,
  useAgentDirectoryScan,
} from "./useAgentDirectoryScan";
import "./Page.css";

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
  const directoryEntry = PRODUCT_DIRECTORY.find(
    (entry) => entry.agentId === rawTarget,
  );
  const requestedSection = agentSection(rawSection);
  const section = requestedSection ?? "models";
  const catalogEntry = directoryEntry
    ? entries.find((entry) => entry.id === directoryEntry.agentId)
    : undefined;
  useFrontendReady(!catalogQuery.isPending || !directoryEntry);
  const scanController = useAgentDirectoryScan({
    autoStart: true,
    active: visible && Boolean(directoryEntry),
  });
  useEffect(() => {
    if (visible && directoryEntry && !requestedSection) {
      setSearchParams(
        { target: directoryEntry.agentId, section: "models" },
        { replace: true },
      );
    }
  }, [visible, directoryEntry, requestedSection, setSearchParams]);
  if (!directoryEntry)
    return visible ? (
      <Navigate to="/connections/sources/models" replace />
    ) : null;
  const returnToDirectory = () => navigate("/connections/sources/models");

  return (
    <div
      className="fy-feature-page fy-agents-page"
      data-testid="agents-page"
      data-view="configuration"
      aria-label="AI 软件配置"
    >
      {catalogQuery.error && catalogQuery.data !== undefined ? (
        <InlineNotice tone="warning">
          暂时无法刷新 Agent 目录，正在显示已加载内容。
        </InlineNotice>
      ) : null}

      {catalogQuery.isPending ? (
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
          description="暂时无法读取该软件的配置，请返回后重试。"
          actions={<Button onClick={returnToDirectory}>返回模型与账号</Button>}
        />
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
