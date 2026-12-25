import {
  Navigate,
  createHashRouter,
  useLocation,
  type RouteObject,
} from "react-router-dom";

import {
  CANONICAL_PRIMARY_PATHS,
  PERSONA_HOME,
  navigationItems,
  resolveLegacyRoute,
  type CanonicalRoutePath,
  type LegacyRoutePath,
} from "../shared/config/navigation";
import { FeatureProvider } from "../shared/features/provider";
import { AppShell } from "../widgets/app-shell/AppShell";
import { PersistentPrimaryOutlet } from "./PersistentPrimaryOutlet";
import { RootError } from "./RootError";

const developmentRoutes: RouteObject[] = import.meta.env.DEV
  ? [
      {
        path: "__dev/ui-lab",
        lazy: async () => {
          const { UiLabPage } = await import("../dev/UiLabPage");

          return { Component: UiLabPage };
        },
      },
    ]
  : [];

function normalizePathname(pathname: string): string {
  const trimmed = pathname.length > 1 ? pathname.replace(/\/+$/, "") : pathname;
  return trimmed.toLowerCase();
}

function createPrimaryRouteMatch(canonicalPath: CanonicalRoutePath) {
  return function PrimaryRouteMatch() {
    const { pathname, search } = useLocation();
    if (pathname !== canonicalPath) {
      return <Navigate to={`${canonicalPath}${search}`} replace />;
    }
    return null;
  };
}

function LegacyRouteRedirect() {
  const { pathname, search } = useLocation();
  const destination =
    resolveLegacyRoute(normalizePathname(pathname), search) ??
    "/workbench?fallback=unknown-route";
  return <Navigate to={destination} replace />;
}

function createSectionPrefixRedirect(legacyAlias: LegacyRoutePath) {
  return function SectionPrefixRedirect() {
    const { search } = useLocation();
    if (!search && legacyAlias === "/prompts")
      return <Navigate to={PERSONA_HOME} replace />;
    if (!search && legacyAlias === "/agents")
      return <Navigate to="/connections/sources/models" replace />;
    const destination =
      resolveLegacyRoute(legacyAlias, search) ??
      "/workbench?fallback=unknown-route";
    return <Navigate to={destination} replace />;
  };
}

const primaryRoutes: RouteObject[] = CANONICAL_PRIMARY_PATHS.map((path) => ({
  path: path.slice(1),
  Component: createPrimaryRouteMatch(path),
}));

const legacyRoutes: RouteObject[] = navigationItems.map((item) => ({
  path: item.legacyPath.slice(1),
  Component: LegacyRouteRedirect,
}));

const sectionPrefixRedirects: RouteObject[] = [
  {
    path: "knowledge",
    Component: createSectionPrefixRedirect("/prompts"),
  },
  {
    path: "connections",
    Component: createSectionPrefixRedirect("/agents"),
  },
  {
    path: "connections/sources",
    Component: createSectionPrefixRedirect("/auth"),
  },
  {
    path: "connections/capabilities",
    Component: createSectionPrefixRedirect("/skills"),
  },
];

export const appRoutes: RouteObject[] = [
  {
    path: "/",
    element: (
      <FeatureProvider>
        <AppShell />
      </FeatureProvider>
    ),
    children: [
      {
        errorElement: <RootError />,
        children: [
          { index: true, element: <Navigate to="/workbench" replace /> },
          ...legacyRoutes,
          ...sectionPrefixRedirects,
          {
            element: <PersistentPrimaryOutlet />,
            children: [
              ...primaryRoutes,
              ...developmentRoutes,
              {
                path: "*",
                element: (
                  <Navigate to="/workbench?fallback=unknown-route" replace />
                ),
              },
            ],
          },
        ],
      },
    ],
  },
];

export function createAppRouter(): ReturnType<typeof createHashRouter> {
  return createHashRouter(appRoutes);
}
