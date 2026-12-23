import {
  mcpAssignmentItem,
  skillAssignmentItem,
} from "../../shared/features/assignment-items";
import type { BulkAssignmentItem } from "../../shared/features/bulk-assignment";
import {
  AssignmentFeedback,
  AssignmentTargets,
} from "../../shared/features/controls/AssignmentTargets";
import { CopyablePath } from "../../shared/features/controls/CopyablePath";
import { ExternalLinkButton } from "../../shared/features/controls/ExternalLinkButton";
import { useSingleAssignmentAction } from "../../shared/features/controls/useAssignmentActions";
import { MCP_TARGETS, SKILL_TARGETS } from "../../shared/features/directory";
import { errorMessage, skillInstallPath } from "../../shared/features/helpers";
import {
  type InstalledSkill,
  type McpServer,
  type McpTargetId,
  type SkillTargetId,
} from "../../shared/features/types";
import { AssignmentPanel } from "../../shared/ui/AssignmentPanel";
import { Button } from "../../shared/ui/Button";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { Badge, InlineNotice } from "../../shared/ui/primitives";
import {
  SKILL_TARGET_LABEL_BY_ID,
  MCP_TARGET_LABEL_BY_ID,
  isMarketSkill,
  githubRepoUrl,
  safePublicDocUrl,
  formatSkillTimestamp,
  skillSourceLabel,
  mcpTransportType,
  MCP_TRANSPORT_LABELS,
  mcpSourceLabel,
  preconfiguredSkillLabels,
  preconfiguredMcpLabels,
} from "./persona-capability-info";

type SingleActions = Omit<
  ReturnType<typeof useSingleAssignmentAction>,
  "toggleSingle" | "toggleSingleMcp"
>;

export function SkillCapabilityDetail({
  skill,
  allSkillItems,
  assignedTargets,
  needsReview,
  updateAvailable,
  updatesError,
  updatesFetching,
  readinessError,
  targetInstallStates,
  actions,
  busy,
  originRef,
  onToggle,
  onCheckUpdates,
  onRetryReadiness,
  onUpdate,
  onUninstall,
}: {
  skill: InstalledSkill;
  allSkillItems: BulkAssignmentItem[];
  assignedTargets: SkillTargetId[];
  needsReview: boolean;
  updateAvailable: boolean;
  updatesError: unknown;
  updatesFetching: boolean;
  readinessError: unknown;
  targetInstallStates: Readonly<Partial<Record<SkillTargetId, boolean>>>;
  actions: SingleActions;
  busy: boolean;
  originRef: DialogOriginRef;
  onToggle: (
    target: SkillTargetId,
    enabled: boolean,
    intent?: "toggle" | "save" | "revoke" | "apply",
  ) => void;
  onCheckUpdates: () => void;
  onRetryReadiness: () => void;
  onUpdate: () => void;
  onUninstall: () => void;
}) {
  const item = skillAssignmentItem(skill);
  const market = isMarketSkill(skill);
  const repo =
    skill.repoOwner && skill.repoName
      ? `${skill.repoOwner}/${skill.repoName}`
      : null;
  const repoUrl =
    skill.repoOwner && skill.repoName
      ? githubRepoUrl(skill.repoOwner, skill.repoName)
      : null;
  const readmeUrl = safePublicDocUrl(skill.readmeUrl);
  const source = skillSourceLabel(skill);
  const assignedLabels = assignedTargets.map(
    (id) => SKILL_TARGET_LABEL_BY_ID[id],
  );
  const preconfigured = preconfiguredSkillLabels(skill);
  const readOnlyBlocked =
    Boolean(skill.readOnly) || Boolean(skill.readOnlyTargets?.length);

  return (
    <div
      className="fy-persona-cap-detail"
      aria-label={`${skill.name} 技能详情`}
    >
      <div className="fy-persona-cap-header">
        <Badge
          tone={
            needsReview
              ? "warning"
              : assignedTargets.length > 0
                ? "accent"
                : "neutral"
          }
        >
          {needsReview
            ? "待核对"
            : assignedTargets.length > 0
              ? `已启用 · ${assignedTargets.length} 款软件`
              : "未启用"}
        </Badge>
        {assignedTargets.length > 0 && <Badge tone="neutral">按需使用</Badge>}
        <Badge tone={repo ? "accent" : "neutral"}>{source}</Badge>
        {updateAvailable && <Badge tone="warning">有更新</Badge>}
      </div>

      <p className="fy-persona-cap-summary">
        {needsReview
          ? "存在待核对的分配变更，请先核对当前状态后再继续调整。"
          : assignedLabels.length > 0
            ? `当前已在 ${assignedLabels.join("、")} 启用，由目标软件按任务按需读取。`
            : preconfigured.length > 0
              ? `尚未在已安装软件中启用；已为 ${preconfigured.join("、")} 保存预配置，安装对应软件后需手动应用。`
              : "尚未分配到任何软件，当前处于未启用状态。"}
      </p>

      {readOnlyBlocked && (
        <InlineNotice tone="warning">
          检测到链接目录：{skill.readOnly ? "此 Skill 来源只读。" : ""}
          {skill.readOnlyTargets?.length
            ? `只读目标：${skill.readOnlyTargets
                .map(
                  (id) =>
                    SKILL_TARGETS.find((target) => target.id === id)?.label ??
                    id,
                )
                .join("、")}。`
            : ""}
          链接及其目标不会写入或删除；请在外部调整链接后刷新。
        </InlineNotice>
      )}

      {Boolean(readinessError) && (
        <InlineNotice tone="warning">
          <div className="fy-feature-card-meta">
            <span>
              部分目标软件安装状态读取失败：{errorMessage(readinessError)}
            </span>
            <Button disabled={busy} onClick={onRetryReadiness}>
              重试读取
            </Button>
          </div>
        </InlineNotice>
      )}

      {Boolean(updatesError) && (
        <InlineNotice tone="warning">
          <div className="fy-feature-card-meta">
            <span>检查更新失败：{errorMessage(updatesError)}</span>
            <Button disabled={busy || updatesFetching} onClick={onCheckUpdates}>
              重试检查
            </Button>
          </div>
        </InlineNotice>
      )}

      <AssignmentFeedback
        item={item}
        actions={actions}
        items={allSkillItems}
        busy={busy}
      />

      <section
        className="fy-persona-cap-section"
        aria-label={`${skill.name} 软件分配`}
      >
        <AssignmentTargets
          item={item}
          installed={targetInstallStates}
          targets={SKILL_TARGETS}
          busy={busy}
          locked={actions.getLockedTargetsForServer(skill.id)}
          originRef={originRef}
          onToggle={(id, targetEnabled, intent) =>
            onToggle(id, targetEnabled, intent)
          }
        >
          {(targets, disabledTargets) => (
            <AssignmentPanel
              dialogOriginRef={originRef}
              apps={skill.apps}
              disabled={busy}
              disabledTargets={disabledTargets}
              labelSuffix={`${skill.name} Skill 分配`}
              onToggle={(app, targetEnabled) => onToggle(app, targetEnabled)}
              targets={targets}
            />
          )}
        </AssignmentTargets>
      </section>

      <section
        className="fy-persona-cap-section"
        aria-label={`${skill.name} 安装信息`}
      >
        <dl className="fy-feature-definition">
          <dt>来源</dt>
          <dd>{source}</dd>
          <dt>分配状态</dt>
          <dd>
            {assignedLabels.length > 0
              ? `已分配（${assignedLabels.join("、")}）`
              : preconfigured.length > 0
                ? `未启用（已保存预配置：${preconfigured.join("、")}）`
                : "未分配（未启用）"}
          </dd>
          {repo && !market && (
            <>
              <dt>仓库</dt>
              <dd>{repo}</dd>
            </>
          )}
          {skill.repoBranch && !market && (
            <>
              <dt>分支</dt>
              <dd>{skill.repoBranch}</dd>
            </>
          )}
          <dt>目录标识</dt>
          <dd>
            <code className="fy-feature-code">{skill.directory}</code>
          </dd>
          <dt>安装目录</dt>
          <dd>
            <CopyablePath revealValue={false} value={skillInstallPath(skill)} />
          </dd>
          {skill.installedAt > 0 && (
            <>
              <dt>安装时间</dt>
              <dd>{formatSkillTimestamp(skill.installedAt)}</dd>
            </>
          )}
          {skill.updatedAt > 0 && (
            <>
              <dt>最近更新</dt>
              <dd>{formatSkillTimestamp(skill.updatedAt)}</dd>
            </>
          )}
        </dl>

        <div className="fy-feature-actions">
          {updateAvailable && (
            <Button
              className="fy-control-button-primary"
              disabled={busy || readOnlyBlocked}
              onClick={onUpdate}
            >
              更新
            </Button>
          )}
          <Button disabled={busy || updatesFetching} onClick={onCheckUpdates}>
            {updatesFetching ? "检查中…" : "检查更新"}
          </Button>
          {repoUrl && (
            <ExternalLinkButton url={repoUrl}>打开仓库</ExternalLinkButton>
          )}
          {readmeUrl && (
            <ExternalLinkButton url={readmeUrl}>查看说明</ExternalLinkButton>
          )}
          <Button
            className="fy-control-button-danger"
            disabled={busy || readOnlyBlocked}
            dialogOriginRef={originRef}
            onClick={onUninstall}
          >
            卸载
          </Button>
        </div>
      </section>
    </div>
  );
}

export function ToolCapabilityDetail({
  server,
  allMcpItems,
  assignedTargets,
  needsReview,
  readinessError,
  targetInstallStates,
  actions,
  busy,
  originRef,
  onToggle,
  onRetryReadiness,
  onDelete,
}: {
  server: McpServer;
  allMcpItems: BulkAssignmentItem[];
  assignedTargets: McpTargetId[];
  needsReview: boolean;
  readinessError: unknown;
  targetInstallStates: Readonly<Partial<Record<SkillTargetId, boolean>>>;
  actions: SingleActions;
  busy: boolean;
  originRef: DialogOriginRef;
  onToggle: (
    target: McpTargetId,
    enabled: boolean,
    intent?: "toggle" | "save" | "revoke" | "apply",
  ) => void;
  onRetryReadiness: () => void;
  onDelete: () => void;
}) {
  const item = mcpAssignmentItem(server);
  const transport = mcpTransportType(server);
  const transportLabel = MCP_TRANSPORT_LABELS[transport];
  const source = mcpSourceLabel(server);
  const assignedLabels = assignedTargets.map(
    (id) => MCP_TARGET_LABEL_BY_ID[id],
  );
  const preconfigured = preconfiguredMcpLabels(server);
  const cleanTags = (server.tags ?? [])
    .map((tag) => tag.trim())
    .filter(Boolean);
  const homepageUrl = safePublicDocUrl(server.homepage);
  const docsUrl = safePublicDocUrl(server.docs);

  return (
    <div
      className="fy-persona-cap-detail"
      aria-label={`${server.name} 工具详情`}
    >
      <div className="fy-persona-cap-header">
        <Badge
          tone={
            needsReview
              ? "warning"
              : assignedTargets.length > 0
                ? "accent"
                : "neutral"
          }
        >
          {needsReview
            ? "待核对"
            : assignedTargets.length > 0
              ? `已启用 · ${assignedTargets.length} 款软件`
              : "未启用"}
        </Badge>
        {assignedTargets.length > 0 && <Badge tone="neutral">按需使用</Badge>}
        <Badge tone="accent">{transportLabel}</Badge>
        <Badge tone="neutral">{source}</Badge>
      </div>

      <p className="fy-persona-cap-summary">
        {needsReview
          ? "存在待核对的分配变更，请先核对当前状态后再继续调整。"
          : assignedLabels.length > 0
            ? `当前已在 ${assignedLabels.join("、")} 启用结构化配置，由目标软件在会话中按需调用。`
            : preconfigured.length > 0
              ? `尚未在已安装软件中启用；已为 ${preconfigured.join("、")} 保存预配置，安装对应软件后需手动应用。`
              : "尚未分配到任何软件，当前处于未启用状态。"}
      </p>

      {Boolean(readinessError) && (
        <InlineNotice tone="warning">
          <div className="fy-feature-card-meta">
            <span>
              部分目标软件安装状态读取失败：{errorMessage(readinessError)}
            </span>
            <Button disabled={busy} onClick={onRetryReadiness}>
              重试读取
            </Button>
          </div>
        </InlineNotice>
      )}

      <AssignmentFeedback
        item={item}
        actions={actions}
        items={allMcpItems}
        busy={busy}
      />

      <section
        className="fy-persona-cap-section"
        aria-label={`${server.name} 软件分配`}
      >
        <AssignmentTargets
          item={item}
          installed={targetInstallStates}
          targets={MCP_TARGETS}
          busy={busy}
          locked={actions.getLockedTargetsForServer(server.id)}
          originRef={originRef}
          onToggle={(id, targetEnabled, intent) =>
            onToggle(id, targetEnabled, intent)
          }
        >
          {(targets, disabledTargets) => (
            <AssignmentPanel
              dialogOriginRef={originRef}
              apps={server.apps}
              disabled={busy}
              disabledTargets={disabledTargets}
              labelSuffix={`${server.name} MCP 分配`}
              onToggle={(app, targetEnabled) => onToggle(app, targetEnabled)}
              targets={targets}
            />
          )}
        </AssignmentTargets>
      </section>

      <section
        className="fy-persona-cap-section"
        aria-label={`${server.name} 结构化信息`}
      >
        <dl className="fy-feature-definition">
          <dt>服务标识</dt>
          <dd>
            <code className="fy-feature-code">{server.id}</code>
          </dd>
          <dt>连接类型</dt>
          <dd>{transportLabel}</dd>
          <dt>导入来源</dt>
          <dd>{source}</dd>
          <dt>分配状态</dt>
          <dd>
            {assignedLabels.length > 0
              ? `已分配（${assignedLabels.join("、")}）`
              : preconfigured.length > 0
                ? `未启用（已保存预配置：${preconfigured.join("、")}）`
                : "未分配（未启用）"}
          </dd>
          {cleanTags.length > 0 && (
            <>
              <dt>标签</dt>
              <dd>{cleanTags.join("、")}</dd>
            </>
          )}
        </dl>

        <div className="fy-feature-actions">
          {homepageUrl && (
            <ExternalLinkButton url={homepageUrl}>主页</ExternalLinkButton>
          )}
          {docsUrl && (
            <ExternalLinkButton url={docsUrl}>查看说明</ExternalLinkButton>
          )}
          <Button
            className="fy-control-button-danger"
            disabled={busy}
            dialogOriginRef={originRef}
            onClick={onDelete}
          >
            删除
          </Button>
        </div>
      </section>
    </div>
  );
}
