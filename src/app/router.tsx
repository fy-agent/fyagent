import {
  Navigate,
  createHashRouter,
  useLocation,
  type RouteObject,
} from "react-router-dom";

import {
  CANONICAL_PRIMARY_PATHS,
  navigationItems,
  resolveLegacyRoute,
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

function PrimaryRouteMatch() {
  return null;
}

function LegacyRouteRedirect() {
  const { pathname, search } = useLocation();
  const destination =
    resolveLegacyRoute(pathname, search) ?? "/workbench?fallback=unknown-route";
  return <Navigate to={destination} replace />;
}

const primaryRoutes: RouteObject[] = CANONICAL_PRIMARY_PATHS.map((path) => ({
  path: path.slice(1),
  Component: PrimaryRouteMatch,
}));

const legacyRoutes: RouteObject[] = navigationItems.map((item) => ({
  path: item.legacyPath.slice(1),
  Component: LegacyRouteRedirect,
}));

const sectionPrefixRedirects: RouteObject[] = [
  {
    path: "knowledge",
    element: <Navigate to="/knowledge/instructions" replace />,
  },
  {
    path: "connections",
    element: <Navigate to="/connections/software" replace />,
  },
  {
    path: "connections/sources",
    element: <Navigate to="/connections/sources/auth" replace />,
  },
  {
    path: "connections/capabilities",
    element: <Navigate to="/connections/capabilities/skills" replace />,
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
