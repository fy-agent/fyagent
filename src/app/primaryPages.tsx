import { lazy, type ComponentType, type LazyExoticComponent } from "react";

import {
  resolveCanonicalPageId,
  resolveLegacyRoute,
  type PageId,
} from "../shared/config/navigation";

type PrimaryPageModule = { default: ComponentType };

function cachedLoader(
  load: () => Promise<PrimaryPageModule>,
): () => Promise<PrimaryPageModule> {
  let promise: Promise<PrimaryPageModule> | null = null;
  return () => {
    promise ??= load().catch((error: unknown) => {
      promise = null;
      throw error;
    });
    return promise;
  };
}

const primaryPageLoaders = {
  agents: cachedLoader(async () => ({
    default: (await import("../pages/agents/Page")).AgentsPage,
  })),
  auth: cachedLoader(async () => ({
    default: (await import("../pages/auth/Page")).AuthPage,
  })),
  models: cachedLoader(async () => ({
    default: (await import("../pages/models/Page")).ModelsPage,
  })),
  skills: cachedLoader(async () => ({
    default: (await import("../pages/skills/Page")).SkillsPage,
  })),
  mcp: cachedLoader(async () => ({
    default: (await import("../pages/mcp/Page")).McpPage,
  })),
  prompts: cachedLoader(async () => ({
    default: (await import("../pages/prompts/Page")).PromptsPage,
  })),
  memory: cachedLoader(async () => ({
    default: (await import("../pages/memory/Page")).MemoryPage,
  })),
  sessions: cachedLoader(async () => ({
    default: (await import("../pages/sessions/Page")).SessionsPage,
  })),
} satisfies Record<PageId, () => Promise<{ default: ComponentType }>>;

export const primaryPages: Record<
  PageId,
  LazyExoticComponent<ComponentType>
> = {
  agents: lazy(primaryPageLoaders.agents),
  auth: lazy(primaryPageLoaders.auth),
  models: lazy(primaryPageLoaders.models),
  skills: lazy(primaryPageLoaders.skills),
  mcp: lazy(primaryPageLoaders.mcp),
  prompts: lazy(primaryPageLoaders.prompts),
  memory: lazy(primaryPageLoaders.memory),
  sessions: lazy(primaryPageLoaders.sessions),
};

export function prefetchPrimaryRoutes(): void {
  for (const load of Object.values(primaryPageLoaders)) {
    // Prefetch is optional. A failed warm-up must not poison a later visit
    // or create an unhandled rejection; actual navigation still shows errors.
    void load().catch(() => undefined);
  }
}

const SECTION_PREFIX_LEGACY_ALIAS: Readonly<Record<string, string>> = {
  "/knowledge": "/prompts",
  "/connections": "/agents",
  "/connections/sources": "/auth",
  "/connections/capabilities": "/skills",
};

function normalizePathname(pathname: string): string {
  const trimmed = pathname.length > 1 ? pathname.replace(/\/+$/, "") : pathname;
  return trimmed.toLowerCase();
}

export function initialPrimaryPageId(hash: string): PageId {
  const cleaned = hash.replace(/^#/, "");
  const queryStart = cleaned.indexOf("?");
  const rawPathname = queryStart < 0 ? cleaned : cleaned.slice(0, queryStart);
  const pathname = normalizePathname(rawPathname);
  const search = queryStart < 0 ? "" : cleaned.slice(queryStart);

  if (!pathname || pathname === "/") return "sessions";
  if (pathname === "/connections" && !search) return "models";
  const direct = resolveCanonicalPageId(pathname);
  if (direct) return direct;

  const migrated = resolveLegacyRoute(
    SECTION_PREFIX_LEGACY_ALIAS[pathname] ?? pathname,
    search,
  );
  if (migrated) {
    const migratedPath = migrated.split("?", 1)[0];
    return resolveCanonicalPageId(migratedPath) ?? "sessions";
  }

  return "sessions";
}

export async function preloadInitialPrimaryRoute(hash: string): Promise<void> {
  await primaryPageLoaders[initialPrimaryPageId(hash)]();
}
