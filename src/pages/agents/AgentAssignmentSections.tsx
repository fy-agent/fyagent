import { useCallback, useRef, useState } from "react";

import type {
  McpTargetId,
  ProductDirectoryEntry,
} from "../../shared/features/directory";
import {
  buildMcpSearchText,
  buildSkillSearchText,
} from "../../shared/features/helpers";
import {
  mcpAssignmentItem,
  skillAssignmentItem,
} from "../../shared/features/assignment-items";
import {
  getBulkAssignmentPendingLocksSnapshot,
  type BulkAssignmentItem,
  type BulkAssignmentKind,
} from "../../shared/features/bulk-assignment";
import { useSingleAssignmentAction } from "../../shared/features/controls/useAssignmentActions";
import { useAssignmentRecovery } from "../../shared/features/controls/useAssignmentRecovery";
import {
  useInstalledSkills,
  useMcpServers,
} from "../../shared/features/queries";
import { useFeatures } from "../../shared/features/provider";
import type { InstalledSkill, McpServer } from "../../shared/features/types";
import { FeatureSearch } from "../../shared/ui/FeatureSearch";
import { WorkBuddyTrustDialog } from "../../shared/ui/WorkBuddyTrustDialog";
import { Button } from "../../shared/ui/Button";
import {
  EmptyState,
  InlineNotice,
  Spinner,
  Switch,
} from "../../shared/ui/primitives";

import { AgentSectionHeader } from "./AgentSectionHeader";

type AssignmentEntry = Extract<
  ProductDirectoryEntry,
  { assignmentId: McpTargetId }
>;
type Catalogue = InstalledSkill[] | Record<string, McpServer>;

function asItems(data: Catalogue) {
  return Array.isArray(data)
    ? data.map(skillAssignmentItem)
    : Object.values(data).map(mcpAssignmentItem);
}

function useAgentAssignment(
  kind: BulkAssignmentKind,
  entry: AssignmentEntry,
  refetch: (options: { throwOnError: true }) => Promise<{ data?: Catalogue }>,
  data: Catalogue,
  onWorkBuddyConfirmed?: () => void,
) {
  const { ports } = useFeatures();
  const writeLockRef = useRef(false);
  const activeId = useRef<string>();
  const target = entry.assignmentId;
  const [busy, setBusy] = useState(false);
  const [lastId, setLastId] = useState<string>();
  const [confirmed, setConfirmed] = useState<boolean>();
  const readPage = useCallback(async () => {
    const result = await refetch({ throwOnError: true });
    return asItems(result.data ?? []);
  }, [refetch]);
  const recovery = useAssignmentRecovery(
    kind,
    ports.changeSnapshots,
    readPage,
    (changes) => {
      if (
        kind === "MCP" &&
        target === "workbuddy" &&
        changes.some((op) => op.target === "workbuddy" && op.enabled)
      )
        onWorkBuddyConfirmed?.();
    },
  );
  const actions = useSingleAssignmentAction<BulkAssignmentItem>({
    kind,
    ports,
    recovery,
    writeLockRef,
    setBusy,
    readItems: async () => {
      const items = asItems(
        kind === "MCP"
          ? await ports.mcp.getAll()
          : await ports.skills.getInstalled(),
      );
      // Absence cannot prove a successful disable. Require the affected
      // resource and an explicit target flag on both reads of this action.
      const id = activeId.current;
      if (
        id &&
        typeof items.find((item) => item.id === id)?.apps[target] !== "boolean"
      ) {
        throw new Error("Missing assignment observation");
      }
      return items;
    },
    toBulkItem: (item) => item,
    refresh: async () => {
      await readPage();
    },
    onConfirmed: setConfirmed,
    onWorkBuddyConfirmed,
  });
  const label = kind === "MCP" ? "MCP" : "Skill";
  // An interrupted submit can precede native inbox discovery, even across
  // a section switch. Keep a read-only check available for that local lock.
  const pending = Object.values(getBulkAssignmentPendingLocksSnapshot()).find(
    (lock) =>
      lock.kind === kind &&
      lock.target === target &&
      !recovery.owns(lock.operationId),
  );
  const feedback = lastId && actions.feedbackByServer[lastId];
  return {
    busy,
    pendingId: busy ? lastId : undefined,
    disabled: (id: string) =>
      busy ||
      actions.verifyingPending ||
      recovery.blocked ||
      actions.getLockedTargetsForServer(id).includes(target),
    toggle: (item: BulkAssignmentItem, enabled: boolean) => {
      if (writeLockRef.current || actions.verifyingPending || recovery.blocked)
        return;
      setLastId(item.id);
      setConfirmed(undefined);
      activeId.current = item.id;
      void actions.toggleSingle(item, target, enabled, "apply").finally(() => {
        activeId.current = undefined;
      });
    },
    notice: (
      <>
        {recovery.notice}
        {!busy && pending && (
          <InlineNotice tone="warning">
            {pending.itemId === lastId && feedback ? (
              <p>{feedback.text}</p>
            ) : (
              <p>无法确认 {label} 设置是否已更新。请先核对分配结果。</p>
            )}
            <p>相关开关已锁定，刷新核对不会重复提交。</p>
            <Button
              disabled={recovery.blocked || actions.verifyingPending}
              onClick={() => {
                setLastId(pending.itemId);
                setConfirmed(undefined);
                void actions.verifyPendingForServer(
                  pending.itemId,
                  asItems(data),
                );
              }}
            >
              刷新核对
            </Button>
          </InlineNotice>
        )}
        {!busy &&
          (!pending && confirmed !== undefined ? (
            <InlineNotice tone="info">{`已在 ${entry.displayName} 中${confirmed ? "启用" : "停用"}此 ${label}。`}</InlineNotice>
          ) : feedback && lastId !== pending?.itemId ? (
            <InlineNotice tone={feedback.tone}>{feedback.text}</InlineNotice>
          ) : null)}
      </>
    ),
  };
}

export function AgentSkillsSection({
  entry,
  onOpenManagement,
}: {
  entry: AssignmentEntry;
  onOpenManagement: () => void;
}) {
  const query = useInstalledSkills();
  const [search, setSearch] = useState("");
  const skills = query.data ?? [];
  const normalizedSearch = search.trim().toLocaleLowerCase();
  const filtered = skills.filter((skill) =>
    buildSkillSearchText(skill).toLocaleLowerCase().includes(normalizedSearch),
  );

  const assignment = useAgentAssignment("Skills", entry, query.refetch, skills);

  return (
    <section
      className="fy-agent-config-section"
      aria-label={`${entry.displayName} Skills 设置`}
    >
      <AgentSectionHeader
        title="当前 Skills"
        actionLabel="管理 Skills"
        onAction={onOpenManagement}
      />
      <FeatureSearch
        value={search}
        onValueChange={setSearch}
        placeholder="搜索名称、说明或仓库"
        ariaLabel={`搜索 ${entry.displayName} 的 Skills`}
        disabled={query.isPending}
      />
      {assignment.notice}
      {assignment.busy ? (
        <InlineNotice tone="info">正在保存 Skill 设置…</InlineNotice>
      ) : null}
      {query.isError && query.data !== undefined ? (
        <InlineNotice tone="warning">
          暂时无法刷新 Skills，正在显示已加载结果。
        </InlineNotice>
      ) : null}
      {query.isPending ? (
        <div className="fy-agent-config-loading">
          <Spinner label="正在读取 Skills" />
          <span>正在读取已安装 Skills</span>
        </div>
      ) : query.isError && query.data === undefined ? (
        <EmptyState
          title="无法读取 Skills"
          actions={<Button onClick={() => void query.refetch()}>重试</Button>}
        />
      ) : skills.length === 0 ? (
        <EmptyState
          title="还没有可用的 Skill"
          description="请先到 Skills 页面安装或导入 Skill。"
        />
      ) : filtered.length === 0 ? (
        <EmptyState title="没有匹配的 Skill" description="请调整搜索关键词。" />
      ) : (
        <div
          className="fy-agent-resource-full-list"
          aria-busy={assignment.busy}
        >
          {filtered.map((skill) => {
            const isAssigned = Boolean(skill.apps[entry.assignmentId]);
            const isPending = assignment.pendingId === skill.id;
            const sourceText =
              skill.repoOwner && skill.repoName
                ? `${skill.repoOwner}/${skill.repoName}`
                : skill.directory;
            return (
              <article
                key={skill.id}
                className="fy-agent-assignment-card"
                data-pending={isPending || undefined}
              >
                <div className="fy-agent-assignment-card-copy">
                  <div className="fy-agent-assignment-card-title">
                    <h3>{skill.name}</h3>
                    {sourceText ? (
                      <span className="fy-agent-assignment-source-badge">
                        {sourceText}
                      </span>
                    ) : null}
                  </div>
                  {skill.description && <p>{skill.description}</p>}
                </div>
                <div className="fy-agent-assignment-card-action">
                  <Switch
                    checked={isAssigned}
                    disabled={
                      assignment.disabled(skill.id) ||
                      skill.readOnlyTargets?.includes(entry.assignmentId)
                    }
                    label={`在 ${entry.displayName} 中使用 ${skill.name}`}
                    onCheckedChange={(enabled) =>
                      assignment.toggle(skillAssignmentItem(skill), enabled)
                    }
                  />
                </div>
              </article>
            );
          })}
        </div>
      )}
    </section>
  );
}

function mcpTransport(server: McpServer): string {
  if (server.server.type) return server.server.type;
  return server.server.url ? "http" : "stdio";
}

export function AgentMcpSection({
  entry,
  onOpenManagement,
}: {
  entry: AssignmentEntry;
  onOpenManagement: () => void;
}) {
  const query = useMcpServers();
  const [search, setSearch] = useState("");
  const [workbuddyTrustOpen, setWorkbuddyTrustOpen] = useState(false);
  const trustOriginRef = useRef<HTMLElement | null>(null);
  const servers = Object.values(query.data ?? {});
  const normalizedSearch = search.trim().toLocaleLowerCase();
  const filtered = servers.filter((server) =>
    buildMcpSearchText(server).toLocaleLowerCase().includes(normalizedSearch),
  );

  const assignment = useAgentAssignment(
    "MCP",
    entry,
    query.refetch,
    query.data ?? {},
    () => setWorkbuddyTrustOpen(true),
  );

  return (
    <section
      className="fy-agent-config-section"
      aria-label={`${entry.displayName} MCP 设置`}
    >
      <AgentSectionHeader
        title="当前 MCP"
        actionLabel="管理 MCP"
        onAction={onOpenManagement}
      />
      <FeatureSearch
        value={search}
        onValueChange={setSearch}
        placeholder="搜索名称、命令、标签或来源"
        ariaLabel={`搜索 ${entry.displayName} 的 MCP`}
        disabled={query.isPending}
      />
      {assignment.notice}
      {assignment.busy ? (
        <InlineNotice tone="info">正在保存 MCP 设置…</InlineNotice>
      ) : null}
      {query.isError && query.data !== undefined ? (
        <InlineNotice tone="warning">
          暂时无法刷新 MCP，正在显示已加载结果。
        </InlineNotice>
      ) : null}
      {query.isPending ? (
        <div className="fy-agent-config-loading">
          <Spinner label="正在读取 MCP" />
          <span>正在读取 MCP 配置</span>
        </div>
      ) : query.isError && query.data === undefined ? (
        <EmptyState
          title="无法读取 MCP"
          actions={<Button onClick={() => void query.refetch()}>重试</Button>}
        />
      ) : servers.length === 0 ? (
        <EmptyState
          title="还没有可用的 MCP"
          description="请先到 MCP 页面导入或添加服务器。"
        />
      ) : filtered.length === 0 ? (
        <EmptyState title="没有匹配的 MCP" description="请调整搜索关键词。" />
      ) : (
        <div
          className="fy-agent-resource-full-list"
          aria-busy={assignment.busy}
        >
          {filtered.map((server) => {
            const isAssigned = Boolean(server.apps[entry.assignmentId]);
            const isPending = assignment.pendingId === server.id;
            const transport = mcpTransport(server);
            return (
              <article
                key={server.id}
                className="fy-agent-assignment-card"
                data-pending={isPending || undefined}
              >
                <div className="fy-agent-assignment-card-copy">
                  <div className="fy-agent-assignment-card-title">
                    <h3>{server.name}</h3>
                    <span className="fy-agent-assignment-source-badge">
                      {transport}
                    </span>
                    {server.source ? (
                      <span className="fy-agent-assignment-source-badge">
                        {server.source}
                      </span>
                    ) : null}
                  </div>
                  {server.description && <p>{server.description}</p>}
                </div>
                <div className="fy-agent-assignment-card-action">
                  <Switch
                    dialogOriginRef={trustOriginRef}
                    checked={isAssigned}
                    disabled={assignment.disabled(server.id)}
                    label={`在 ${entry.displayName} 中使用 ${server.name}`}
                    onCheckedChange={(enabled) =>
                      assignment.toggle(mcpAssignmentItem(server), enabled)
                    }
                  />
                </div>
              </article>
            );
          })}
        </div>
      )}
      <WorkBuddyTrustDialog
        originRef={trustOriginRef}
        open={workbuddyTrustOpen}
        onOpenChange={setWorkbuddyTrustOpen}
      />
    </section>
  );
}
