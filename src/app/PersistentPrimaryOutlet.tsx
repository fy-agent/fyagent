import { Outlet, useLocation, useNavigate } from "react-router-dom";
import { memo, Suspense, useState, type ReactNode } from "react";

import {
  navigationItems,
  parseRouteFallbackReason,
  resolveCanonicalPageId,
  resolvePrimaryNavId,
  ROUTE_FALLBACK_COPY,
  type PageId,
} from "../shared/config/navigation";
import { useFrontendReady } from "../shared/platform/useFrontendReady";
import { Button } from "../shared/ui/Button";
import { PersistentSurface } from "../shared/ui/PersistentSurface";
import { InlineNotice } from "../shared/ui/primitives";
import { primaryPages } from "./primaryPages";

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

  const [mountedPages, setMountedPages] = useState<ReadonlySet<PageId>>(
    () => new Set<PageId>(activePageId ? [activePageId] : []),
  );
  if (activePageId && !mountedPages.has(activePageId)) {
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
      <div className="fy-workspace-stage">
        {navigationItems
          .filter(
            (item) => mountedPages.has(item.id) || item.id === activePageId,
          )
          .map((item) => (
            <PersistentSurface key={item.id} active={item.id === activePageId}>
              {lazyPage(<CommittedPrimaryPage id={item.id} />)}
            </PersistentSurface>
          ))}
      </div>
    </div>
  );
}
