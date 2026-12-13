import { CaretDownIcon } from "@phosphor-icons/react/dist/csr/CaretDown";
import { useEffect, useRef, useState, type ReactNode } from "react";

import { mcpInstallDirectory } from "../../shared/features/helpers";
import { redactMcpArgs, redactMcpUrl } from "../../shared/features/mcpSecurity";
import {
  MCP_IMPORT_SOURCES,
  type RemoteMcpProbeCategory,
  type RemoteMcpProbeResult,
} from "../../shared/features/mcp";
import { useFeatures } from "../../shared/features/provider";
import {
  MCP_TARGETS,
  type McpServer,
  type McpTargetId,
} from "../../shared/features/types";
import { Button } from "../../shared/ui/Button";
import {
  Collapsible,
  CollapsibleCaret,
  CollapsibleContent,
  CollapsibleTrigger,
} from "../../shared/ui/Collapsible";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { Badge, InlineNotice } from "../../shared/ui/primitives";
import { AssignmentPanel } from "../../shared/ui/AssignmentPanel";
import { CopyablePath } from "../../shared/features/controls/CopyablePath";
import { ExternalLinkButton } from "../../shared/features/controls/ExternalLinkButton";
import { findCatalogItem, MCP_PROVENANCE_LABEL } from "./catalog";
import { useActiveProject } from "../../shared/features/active-project";
import { usePersistentVisibility } from "../../shared/ui/PersistentSurface";
import { ToolCatalogPanel } from "./tool-catalog";
import { transportOf } from "./constants";

const REMOTE_PROBE_LABELS: Readonly<Record<RemoteMcpProbeCategory, string>> = {
  handshake_ok: "远程握手通过",
  auth_required: "需要鉴权",
  protocol_mismatch: "协议不匹配",
  timeout: "连接超时",
  network_error: "网络异常",
};

function formatProbeTime(ms: number): string {
  return new Intl.DateTimeFormat("zh-CN", {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
  }).format(new Date(ms));
}

function isPlaintextRemoteHttpUrl(raw: string): boolean {
  try {
    const parsed = new URL(raw);
    if (parsed.protocol !== "http:") return false;
    const host = parsed.hostname.toLowerCase();
    return (
      host !== "127.0.0.1" &&
      host !== "localhost" &&
      host !== "::1" &&
      host !== "[::1]"
    );
  } catch {
    return false;
  }
}

export function ServerDetail({
  originRef,
  server,
  busy,
  disabledTargets,
  onToggle,
  onEdit,
  onDelete,
  onInspect,
  showAssignment,
  assignmentPanel,
}: {
  originRef?: DialogOriginRef;
  server: McpServer;
  busy: boolean;
  disabledTargets?: readonly McpTargetId[];
  onToggle: (app: McpTargetId, enabled: boolean) => void;
  onEdit: () => void;
  onDelete: () => void;
  onInspect: () => void;
  showAssignment: boolean;
  assignmentPanel?: ReactNode;
}) {
  const { ports } = useFeatures();
  const visible = usePersistentVisibility();
  const project = useActiveProject(visible);
  const [installationOpen, setInstallationOpen] = useState(false);
  const spec = server.server;
  const transport = transportOf(server);
  const remoteUrl =
    transport !== "stdio" && typeof spec.url === "string"
      ? spec.url.trim()
      : "";
  const remoteScopeKey = JSON.stringify([
    server.id,
    transport,
    remoteUrl,
    spec.headers ?? null,
    spec.http_headers ?? null,
    spec.env_http_headers ?? null,
    spec.bearer_token_env_var ?? null,
  ]);
  const [trackedRemoteScopeKey, setTrackedRemoteScopeKey] =
    useState(remoteScopeKey);
  const [remoteProbe, setRemoteProbe] = useState<{
    scopeKey: string;
    phase: "idle" | "probing" | "done";
    result: RemoteMcpProbeResult | null;
    error: string | null;
  }>({
    scopeKey: remoteScopeKey,
    phase: "idle",
    result: null,
    error: null,
  });
  if (trackedRemoteScopeKey !== remoteScopeKey) {
    setTrackedRemoteScopeKey(remoteScopeKey);
    setRemoteProbe({
      scopeKey: remoteScopeKey,
      phase: "idle",
      result: null,
      error: null,
    });
  }
  const mountedRef = useRef(true);
  const probeSeqRef = useRef(0);
  const remoteScopeRef = useRef(remoteScopeKey);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    remoteScopeRef.current = remoteScopeKey;
    probeSeqRef.current += 1;
  }, [remoteScopeKey]);

  const activeRemoteProbe =
    remoteProbe.scopeKey === remoteScopeKey
      ? remoteProbe
      : {
          scopeKey: remoteScopeKey,
          phase: "idle" as const,
          result: null,
          error: null,
        };

  const runRemoteProbe = async () => {
    if (!remoteUrl || busy || activeRemoteProbe.phase === "probing") return;
    const reqScopeKey = remoteScopeKey;
    const seq = probeSeqRef.current + 1;
    probeSeqRef.current = seq;
    setRemoteProbe({
      scopeKey: reqScopeKey,
      phase: "probing",
      result: null,
      error: null,
    });
    try {
      const result = await ports.mcp.probeRemote(server.id);
      if (
        !mountedRef.current ||
        probeSeqRef.current !== seq ||
        remoteScopeRef.current !== reqScopeKey
      ) {
        return;
      }
      setRemoteProbe({
        scopeKey: reqScopeKey,
        phase: "done",
        result,
        error: null,
      });
    } catch (caught) {
      if (
        !mountedRef.current ||
        probeSeqRef.current !== seq ||
        remoteScopeRef.current !== reqScopeKey
      ) {
        return;
      }
      const reason = caught instanceof Error ? caught.message : caught;
      setRemoteProbe({
        scopeKey: reqScopeKey,
        phase: "done",
        result: null,
        error:
          typeof reason === "string" && reason.trim()
            ? reason.trim()
            : "无法发起远程握手测试",
      });
    }
  };

  const catalogItem = findCatalogItem(server.id);
  const sourceLabel = server.sources?.length
    ? server.sources
        .map(
          (id) => MCP_IMPORT_SOURCES.find((source) => source.id === id)?.label,
        )
        .join("、")
    : "未记录导入来源";
  const assignedCount = MCP_IMPORT_SOURCES.filter(
    (source) => server.apps[source.id],
  ).length;
  const installDirectory = mcpInstallDirectory(spec);
  const description = server.description?.trim() || catalogItem?.description;
  const homepage = server.homepage || catalogItem?.homepage;
  const docs = server.docs || catalogItem?.docs;

  return (
    <section
      className="fy-feature-panel fy-feature-detail fy-feature-detail-scroll"
      aria-label="MCP 详情"
    >
      <div className="fy-feature-detail-header">
        <div className="fy-feature-detail-title">
          <h2>{server.name}</h2>
          <Badge tone="accent">{transport}</Badge>
          <Badge tone="neutral">
            {server.sources && server.sources.length > 1
              ? `${server.sources.length} 个导入来源`
              : sourceLabel}
          </Badge>
        </div>
        {description && <p className="fy-feature-intro">{description}</p>}
        <p className="fy-feature-description">
          {assignedCount ? `已分配 ${assignedCount} 个目标` : "尚未分配"}
        </p>
        <div className="fy-feature-actions">
          <Button dialogOriginRef={originRef} onClick={onEdit} disabled={busy}>
            编辑
          </Button>
          {remoteUrl ? (
            <Button
              onClick={() => void runRemoteProbe()}
              disabled={busy || activeRemoteProbe.phase === "probing"}
            >
              {activeRemoteProbe.phase === "probing"
                ? "正在握手…"
                : "测试远程连接"}
            </Button>
          ) : null}
          <Button
            dialogOriginRef={originRef}
            onClick={onInspect}
            disabled={busy}
          >
            本地协议诊断
          </Button>
          <Button
            className="fy-control-button-danger"
            onClick={onDelete}
            dialogOriginRef={originRef}
            disabled={busy}
          >
            删除
          </Button>
        </div>
        {remoteUrl &&
        (activeRemoteProbe.result?.plaintextHttp ||
          isPlaintextRemoteHttpUrl(remoteUrl)) ? (
          <InlineNotice tone="warning">
            该远程 MCP 使用明文 HTTP 地址，自定义请求头与凭据未经 TLS
            加密，建议改用 HTTPS。
          </InlineNotice>
        ) : null}
        {remoteUrl &&
        activeRemoteProbe.phase === "done" &&
        activeRemoteProbe.result ? (
          <div
            className="fy-mcp-remote-probe-summary"
            role="status"
            data-testid="mcp-remote-probe-result"
            data-probe-category={activeRemoteProbe.result.category}
          >
            <Badge tone={activeRemoteProbe.result.ok ? "accent" : "warning"}>
              {REMOTE_PROBE_LABELS[activeRemoteProbe.result.category]}
              {activeRemoteProbe.result.ok &&
              activeRemoteProbe.result.latencyMs !== null
                ? ` · ${activeRemoteProbe.result.latencyMs} ms`
                : activeRemoteProbe.result.httpStatus !== null
                  ? ` (${activeRemoteProbe.result.httpStatus})`
                  : ""}
            </Badge>
            <span className="fy-mcp-card-note">
              {[
                activeRemoteProbe.result.serverName
                  ? [
                      activeRemoteProbe.result.serverName,
                      activeRemoteProbe.result.serverVersion,
                    ]
                      .filter(Boolean)
                      .join(" ")
                  : null,
                activeRemoteProbe.result.protocolVersion
                  ? `协议 ${activeRemoteProbe.result.protocolVersion}`
                  : null,
                activeRemoteProbe.result.message,
                `上次核验 ${formatProbeTime(activeRemoteProbe.result.verifiedAtMs)}`,
              ]
                .filter(Boolean)
                .join(" · ")}
            </span>
          </div>
        ) : null}
        {remoteUrl &&
        activeRemoteProbe.phase === "done" &&
        activeRemoteProbe.error ? (
          <InlineNotice tone="warning">{activeRemoteProbe.error}</InlineNotice>
        ) : null}
      </div>
      <div className="fy-feature-info-grid">
        <Collapsible
          open={installationOpen}
          onOpenChange={setInstallationOpen}
          asChild
        >
          <section className="fy-feature-info-card" aria-label="安装信息">
            <h3>
              <CollapsibleTrigger asChild>
                <Button>
                  安装信息
                  <CollapsibleCaret open={installationOpen}>
                    <CaretDownIcon size={16} />
                  </CollapsibleCaret>
                </Button>
              </CollapsibleTrigger>
            </h3>
            <CollapsibleContent open={installationOpen}>
              <dl className="fy-feature-definition">
                <dt>导入来源</dt>
                <dd>{sourceLabel}</dd>
                {catalogItem && (
                  <>
                    <dt>发布方</dt>
                    <dd>{catalogItem.publisher}</dd>
                    <dt>目录收录依据</dt>
                    <dd>{MCP_PROVENANCE_LABEL[catalogItem.provenance]}</dd>
                  </>
                )}
                <dt>ID</dt>
                <dd>
                  <code className="fy-feature-code">{server.id}</code>
                </dd>
                {installDirectory && (
                  <>
                    <dt>安装目录</dt>
                    <dd>
                      <CopyablePath
                        revealValue={false}
                        value={installDirectory}
                      />
                    </dd>
                  </>
                )}
                {spec.command && (
                  <>
                    <dt>命令</dt>
                    <dd>
                      <code className="fy-feature-code">{spec.command}</code>
                    </dd>
                  </>
                )}
                {spec.args && spec.args.length > 0 && (
                  <>
                    <dt>参数</dt>
                    <dd>
                      {redactMcpArgs(spec.args).map((argument, index) => (
                        <code
                          className="fy-feature-code"
                          key={`${argument}-${index}`}
                        >
                          {argument}
                        </code>
                      ))}
                    </dd>
                  </>
                )}
                {spec.cwd && spec.cwd.trim() !== installDirectory && (
                  <>
                    <dt>工作目录</dt>
                    <dd>
                      <code className="fy-feature-code">{spec.cwd}</code>
                    </dd>
                  </>
                )}
                {remoteUrl && (
                  <>
                    <dt>URL</dt>
                    <dd>
                      <code className="fy-feature-code">
                        {redactMcpUrl(remoteUrl)}
                      </code>
                    </dd>
                  </>
                )}
                {spec.env && (
                  <>
                    <dt>环境变量</dt>
                    <dd>{Object.keys(spec.env).length} 项（仅在编辑时显示）</dd>
                  </>
                )}
                {spec.headers && (
                  <>
                    <dt>请求头</dt>
                    <dd>
                      {Object.keys(spec.headers).length} 项（仅在编辑时显示）
                    </dd>
                  </>
                )}
              </dl>
              {(homepage || docs) && (
                <div className="fy-feature-actions">
                  {homepage && (
                    <ExternalLinkButton url={homepage}>主页</ExternalLinkButton>
                  )}
                  {docs && (
                    <ExternalLinkButton url={docs}>说明</ExternalLinkButton>
                  )}
                </div>
              )}
            </CollapsibleContent>
          </section>
        </Collapsible>
      </div>
      {project.data?.scope && !project.isError && (
        <ToolCatalogPanel
          key={project.data.scope + server.id}
          port={ports.toolCatalog}
          scope={project.data.scope}
          serverId={server.id}
          active={visible && !busy}
        />
      )}
      {showAssignment && (
        <div className="fy-feature-inline-assignment">
          {assignmentPanel ?? (
            <AssignmentPanel
              dialogOriginRef={originRef}
              apps={server.apps}
              disabled={busy}
              labelSuffix="MCP 分配"
              disabledTargets={disabledTargets}
              onToggle={onToggle}
              targets={MCP_TARGETS}
            />
          )}
        </div>
      )}
    </section>
  );
}
