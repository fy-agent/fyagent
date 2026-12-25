import { ArrowClockwiseIcon } from "@phosphor-icons/react/dist/csr/ArrowClockwise";
import { ArrowLeftIcon } from "@phosphor-icons/react/dist/csr/ArrowLeft";
import { SessionRows } from "./SessionRows";
import { SessionTransfer } from "./SessionTransfer";
import { Button } from "../../../shared/ui/Button";
import { FeatureSearch } from "../../../shared/ui/FeatureSearch";
import {
  parseMigrationError,
  PROVIDER_LABELS,
  RESTORE_STAGE_LABELS,
  SUPPORTED_PROVIDER_IDS,
  type RestoreAttempt,
  type RestoreStage,
  type SessionMeta,
} from "../../../shared/features/session-migration";

export interface SessionsMasterPaneProps {
  viewMode: "sessions" | "attempts";
  onChangeViewMode: (mode: "sessions" | "attempts") => void;
  sessions: SessionMeta[];
  filteredSessions: SessionMeta[];
  loadingSessions: boolean;
  sessionsError: boolean;
  sessionsLoadError: unknown;
  onRefetchSessions: () => void;
  providerFilter: string;
  onChangeProviderFilter: (providerId: string) => void;
  searchQuery: string;
  onChangeSearchQuery: (query: string) => void;
  activeStableKey: string | null;
  onSelectSessionKey: (key: string) => void;
  onExport: (sessions: SessionMeta[], origin: HTMLElement | null) => void;
  onImport: (origin: HTMLElement | null) => void;
  attempts: RestoreAttempt[];
  attemptsError: boolean;
  attemptsLoadError: unknown;
  onRefetchAttempts: () => void;
  activeAttemptId: string | undefined;
  onSelectAttemptId: (attemptId: string) => void;
}

export function SessionsMasterPane({
  viewMode,
  onChangeViewMode,
  sessions,
  filteredSessions,
  loadingSessions,
  sessionsError,
  sessionsLoadError,
  onRefetchSessions,
  providerFilter,
  onChangeProviderFilter,
  searchQuery,
  onChangeSearchQuery,
  activeStableKey,
  onSelectSessionKey,
  onExport,
  onImport,
  attempts,
  attemptsError,
  attemptsLoadError,
  onRefetchAttempts,
  activeAttemptId,
  onSelectAttemptId,
}: SessionsMasterPaneProps) {
  return (
    <aside className="fy-sessions-master-pane" aria-label="会话列表">
      <header className="fy-thread-toolbar">
        {viewMode === "attempts" ? (
          <Button onClick={() => onChangeViewMode("sessions")}>
            <ArrowLeftIcon />
            返回会话
          </Button>
        ) : (
          <>
            <h1>会话</h1>
            <small>{filteredSessions.length}</small>
            <Button
              className="fy-control-button-ghost fy-thread-sync"
              onClick={onRefetchSessions}
              disabled={loadingSessions}
            >
              <ArrowClockwiseIcon size={15} />
              {loadingSessions ? "扫描中" : "重新扫描"}
            </Button>
          </>
        )}
        <SessionTransfer
          sessions={sessions}
          active={activeStableKey}
          onExport={onExport}
          onImport={onImport}
          attemptCount={attempts.length}
          onHistory={() => onChangeViewMode("attempts")}
        />
      </header>
      {viewMode === "sessions" ? (
        <>
          <div className="fy-thread-filter">
            <FeatureSearch
              value={searchQuery}
              onValueChange={onChangeSearchQuery}
              placeholder="搜索项目、会话或摘要"
              ariaLabel="搜索会话"
            />
            <select
              className="fy-control-select"
              aria-label="按软件筛选"
              value={providerFilter}
              onChange={(e) => onChangeProviderFilter(e.target.value)}
            >
              <option value="all">全部软件</option>
              {SUPPORTED_PROVIDER_IDS.filter(
                (id) =>
                  id === providerFilter ||
                  sessions.some((s) => s.providerId === id),
              ).map((id) => (
                <option value={id} key={id}>
                  {PROVIDER_LABELS[id]}
                </option>
              ))}
            </select>
          </div>
          <div className="fy-thread-groups" key={providerFilter + searchQuery}>
            {sessionsError ? (
              <p role="alert">
                {parseMigrationError(sessionsLoadError).message} 请重新扫描。
              </p>
            ) : filteredSessions.length ? (
              <SessionRows
                sessions={filteredSessions}
                active={activeStableKey}
                onSelect={onSelectSessionKey}
              />
            ) : (
              <p className="fy-thread-zero" role="status">
                {loadingSessions
                  ? "正在读取本机会话…"
                  : sessions.length
                    ? "没有找到相关会话"
                    : "还没有找到本机会话"}
              </p>
            )}
          </div>
        </>
      ) : (
        <div className="fy-attempts-view" role="list">
          {attemptsError ? (
            <div
              style={{
                padding: "32px 16px",
                textAlign: "center",
                display: "flex",
                flexDirection: "column",
                alignItems: "center",
                gap: "10px",
              }}
              role="alert"
            >
              <strong
                style={{ color: "var(--fy-danger-text)", fontSize: "13px" }}
              >
                恢复记录加载失败
              </strong>
              <span
                style={{
                  fontSize: "12px",
                  color: "var(--fy-text-secondary)",
                }}
              >
                {parseMigrationError(attemptsLoadError).message}
              </span>
              <Button
                type="button"
                className="fy-btn-subtle"
                onClick={onRefetchAttempts}
              >
                重新加载
              </Button>
            </div>
          ) : attempts.length === 0 ? (
            <div
              style={{
                padding: "32px 16px",
                textAlign: "center",
                color: "var(--fy-text-tertiary)",
                fontSize: "13px",
              }}
            >
              暂无跨设备恢复记录。
              <br />
              在「会话迁移」中导入会话。
            </div>
          ) : (
            attempts.map((a: RestoreAttempt) => {
              const isSelected = a.attemptId === activeAttemptId;
              return (
                <div
                  key={a.attemptId}
                  role="listitem"
                  tabIndex={0}
                  className={`fy-attempt-item-card ${isSelected ? "selected" : ""}`}
                  onClick={() => onSelectAttemptId(a.attemptId)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault();
                      onSelectAttemptId(a.attemptId);
                    }
                  }}
                >
                  <div className="fy-attempt-item-top">
                    <span className="fy-session-item-provider-tag">
                      {PROVIDER_LABELS[a.targetProviderId] ??
                        a.targetProviderId}
                    </span>
                    <span className="fy-attempt-stage-badge">
                      {RESTORE_STAGE_LABELS[a.stage as RestoreStage] ?? a.stage}
                    </span>
                  </div>
                  <div className="fy-attempt-item-workspace">
                    工作区: {a.targetWorkspace}
                  </div>
                  <div className="fy-attempt-item-time">
                    {new Date(a.createdAt).toLocaleString()}
                  </div>
                </div>
              );
            })
          )}
        </div>
      )}
    </aside>
  );
}
