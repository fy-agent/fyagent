import { Link, Outlet, useLocation, useNavigate } from "react-router-dom";
import { lazy, memo, Suspense, useState, type ReactNode } from "react";

import {
  isPersonaHome,
  navigationItems,
  parseRouteFallbackReason,
  resolveCanonicalPageId,
  resolvePrimaryNavId,
  ROUTE_FALLBACK_COPY,
  softwareDestinationFromReturn,
  WORKSPACE_SECTION_SLOTS,
  type PageId,
} from "../shared/config/navigation";
import {
  agentReturnDescriptorFromManagementSearch,
  agentReturnDescriptorFromSearch,
  appendAgentReturnToPath,
} from "../shared/features/agent-navigation";
import { useFirstUseGuideState } from "../shared/features/queries";
import { useFrontendReady } from "../shared/platform/useFrontendReady";
import { Button } from "../shared/ui/Button";
import { PersistentSurface } from "../shared/ui/PersistentSurface";
import { usePrimaryNavigationOrigin } from "../shared/ui/PrimaryBlocker";
import { InlineNotice } from "../shared/ui/primitives";
import { primaryPages } from "./primaryPages";

const WorkbenchHome = lazy(async () => ({
  default: (await import("../pages/agents/WorkbenchHome")).WorkbenchHome,
}));

const CommittedPrimaryPage = memo(function CommittedPrimaryPage({
  id,
}: {
  id: PageId;
}) {
  // These two pages wait for their small local initial snapshot. Other pages
  // already have usable local navigation/forms while optional data loads.
  useFrontendReady(id !== "agents" && id !== "auth");
  const Page = primaryPages[id];
  return <Page />;
});

function lazyPage(page: ReactNode): ReactNode {
  return (
    <Suspense
      fallback={
        <div className="fy-feature-route-loading" role="status">
          正在加载页面
        </div>
      }
    >
      {page}
    </Suspense>
  );
}

function withPageId(
  current: ReadonlySet<PageId>,
  pageId: PageId,
): ReadonlySet<PageId> {
  if (current.has(pageId)) return current;
  const next = new Set(current);
  next.add(pageId);
  return next;
}

function WorkspaceSubNav({
  pathname,
  search,
  activePageId,
}: {
  pathname: string;
  search: string;
  activePageId: PageId;
}) {
  const primaryNavId = resolvePrimaryNavId(pathname);
  const guide = useFirstUseGuideState(pathname === "/workbench");
  const captureOrigin = usePrimaryNavigationOrigin();

  const agentReturnDescriptor =
    activePageId === "agents"
      ? agentReturnDescriptorFromSearch(search)
      : agentReturnDescriptorFromManagementSearch(search);

  const destinationFor = (targetPath: string, pageId: PageId) => {
    if (pageId === "agents") {
      return activePageId !== "agents" && agentReturnDescriptor
        ? softwareDestinationFromReturn(
            agentReturnDescriptor.agentId,
            agentReturnDescriptor.section,
          )
        : targetPath;
    }
    return agentReturnDescriptor
      ? appendAgentReturnToPath(targetPath, agentReturnDescriptor)
      : targetPath;
  };

  if (primaryNavId === "workbench") {
    const requested = new URLSearchParams(search).get("view");
    const section =
      pathname === "/workbench/sessions"
        ? "sessions"
        : requested === "projects" || requested === "task"
          ? requested
          : guide.isPending
            ? null
            : guide.data === "pending"
              ? "task"
              : "projects";
    return (
      <nav className="fy-workspace-subnav" aria-label="工作台分区">
        <div className="fy-workspace-subnav-primary">
          {[
            ["projects", "项目", "/workbench?view=projects"],
            ["task", "处理文字", "/workbench?view=task"],
            ["sessions", "会话", "/workbench/sessions"],
          ].map(([id, label, to]) => (
            <Link
              key={id}
              to={to}
              className="fy-workspace-subnav-link"
              aria-current={section === id ? "page" : undefined}
              onClick={(event) => {
                if (!event.defaultPrevented && event.button === 0)
                  captureOrigin(event.currentTarget, to);
              }}
            >
              {label}
            </Link>
          ))}
        </div>
      </nav>
    );
  }

  if (isPersonaHome(pathname, search)) return null;
  if (primaryNavId === "knowledge") {
    return (
      <nav
        className="fy-workspace-subnav"
        aria-label="资料与记忆分区"
        data-testid="workspace-subnav"
      >
        <div className="fy-workspace-subnav-primary">
          {WORKSPACE_SECTION_SLOTS.knowledge.map((slot) => {
            const to = destinationFor(slot.path, slot.pageId);
            const active = activePageId === slot.pageId;
            return (
              <Link
                key={slot.id}
                to={to}
                className="fy-workspace-subnav-link"
                aria-current={active ? "page" : undefined}
                onClick={(event) => {
                  if (!event.defaultPrevented && event.button === 0) {
                    captureOrigin(event.currentTarget, to);
                  }
                }}
              >
                {slot.label}
              </Link>
            );
          })}
        </div>
      </nav>
    );
  }

  if (primaryNavId === "connections") {
    const isSources = activePageId === "auth" || activePageId === "models";
    const isCapabilities = activePageId === "skills" || activePageId === "mcp";
    const activePanels = isSources
      ? WORKSPACE_SECTION_SLOTS.connections[1].panels
      : isCapabilities
        ? WORKSPACE_SECTION_SLOTS.connections[2].panels
        : null;

    return (
      <nav
        className="fy-workspace-subnav"
        aria-label="连接与能力分区"
        data-testid="workspace-subnav"
      >
        <div className="fy-workspace-subnav-primary">
          <Link
            to={destinationFor("/connections/software", "agents")}
            className="fy-workspace-subnav-link"
            aria-current={activePageId === "agents" ? "page" : undefined}
            onClick={(event) => {
              const to = destinationFor("/connections/software", "agents");
              if (!event.defaultPrevented && event.button === 0) {
                captureOrigin(event.currentTarget, to);
              }
            }}
          >
            软件列表
          </Link>
          <Link
            to={destinationFor(
              activePageId === "models"
                ? "/connections/sources/models"
                : "/connections/sources/auth",
              activePageId === "models" ? "models" : "auth",
            )}
            className="fy-workspace-subnav-link"
            aria-current={isSources ? "page" : undefined}
            onClick={(event) => {
              const to = destinationFor("/connections/sources/auth", "auth");
              if (!event.defaultPrevented && event.button === 0) {
                captureOrigin(event.currentTarget, to);
              }
            }}
          >
            来源与账号
          </Link>
          <Link
            to={destinationFor(
              activePageId === "mcp"
                ? "/connections/capabilities/mcp"
                : "/connections/capabilities/skills",
              activePageId === "mcp" ? "mcp" : "skills",
            )}
            className="fy-workspace-subnav-link"
            aria-current={isCapabilities ? "page" : undefined}
            onClick={(event) => {
              const to = destinationFor(
                "/connections/capabilities/skills",
                "skills",
              );
              if (!event.defaultPrevented && event.button === 0) {
                captureOrigin(event.currentTarget, to);
              }
            }}
          >
            能力与权限审计
          </Link>
        </div>
        {activePanels ? (
          <div
            className="fy-workspace-subnav-panels"
            role="group"
            aria-label={isSources ? "来源与账号子视图" : "能力与权限子视图"}
          >
            {activePanels.map((panel) => {
              const to = destinationFor(panel.path, panel.pageId);
              const active = activePageId === panel.pageId;
              return (
                <Link
                  key={panel.id}
                  to={to}
                  className="fy-workspace-subnav-pill"
                  aria-current={active ? "page" : undefined}
                  onClick={(event) => {
                    if (!event.defaultPrevented && event.button === 0) {
                      captureOrigin(event.currentTarget, to);
                    }
                  }}
                >
                  {panel.label}
                </Link>
              );
            })}
          </div>
        ) : null}
      </nav>
    );
  }

  return null;
}

/**
 * Keeps visited primary routes mounted behind PersistentSurface.
 * New pages are registered with the React-allowed during-render setState
 * adjustment so the first paint already includes the destination page.
 */
export function PersistentPrimaryOutlet() {
  const { pathname, search } = useLocation();
  const navigate = useNavigate();
  const activePageId = resolveCanonicalPageId(pathname);
  const fallbackReason =
    pathname === "/workbench" ? parseRouteFallbackReason(search) : null;

  const home = pathname === "/workbench";
  const [mountedHome, setMountedHome] = useState(home);
  if (home && !mountedHome) setMountedHome(true);
  const [mountedPages, setMountedPages] = useState<ReadonlySet<PageId>>(
    () => new Set<PageId>(home ? [] : [activePageId ?? "sessions"]),
  );

  if (!home && activePageId && !mountedPages.has(activePageId)) {
    setMountedPages((current) => withPageId(current, activePageId));
  }

  if (!activePageId) {
    return <Outlet />;
  }

  return (
    <div
      className="fy-workspace-host"
      data-workspace={resolvePrimaryNavId(pathname)}
    >
      {fallbackReason ? (
        <div
          className="fy-route-fallback-bar"
          data-testid="route-fallback-notice"
        >
          <InlineNotice tone="warning">
            <span className="fy-route-fallback-row">
              <span>{ROUTE_FALLBACK_COPY[fallbackReason]}</span>
              <Button
                className="fy-control-button-ghost fy-route-fallback-dismiss"
                onClick={() => navigate("/workbench", { replace: true })}
              >
                知道了
              </Button>
            </span>
          </InlineNotice>
        </div>
      ) : null}
      <WorkspaceSubNav
        pathname={pathname}
        search={search}
        activePageId={activePageId}
      />
      <div className="fy-workspace-stage">
        {mountedHome && (
          <PersistentSurface key="workbench-home" active={home}>
            {lazyPage(<WorkbenchHome />)}
          </PersistentSurface>
        )}
        {navigationItems
          .filter(
            (item) =>
              mountedPages.has(item.id) || (!home && item.id === activePageId),
          )
          .map((item) => (
            <PersistentSurface
              key={item.id}
              active={!home && item.id === activePageId}
            >
              {lazyPage(<CommittedPrimaryPage id={item.id} />)}
            </PersistentSurface>
          ))}
      </div>
    </div>
  );
}
