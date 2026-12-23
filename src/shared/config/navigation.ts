import {
  AGENT_SECTION_IDS,
  agentReturnDescriptorFromManagementSearch,
  type AgentSection,
} from "../features/agent-navigation";
import {
  AGENT_CATALOG_IDS,
  MODEL_DIRECTORY_IDS,
  PRODUCT_DIRECTORY,
  PROMPT_APP_IDS,
  type AgentCatalogId,
  type ModelDirectoryId,
  type PromptAppId,
} from "../features/directory";
import type { ManagedAuthConsumer } from "../features/managed-auth";

export const PERSONA_HOME = "/knowledge/instructions?view=persona";
export function isPersonaHome(pathname: string, search: string) {
  return (
    pathname === "/knowledge/instructions" &&
    new URLSearchParams(search).get("view") === "persona"
  );
}

export type PrimaryNavId = "workbench" | "knowledge" | "connections";

export type PageId =
  | "agents"
  | "sessions"
  | "auth"
  | "models"
  | "skills"
  | "mcp"
  | "prompts"
  | "memory";

export type CanonicalRoutePath =
  | "/workbench"
  | "/workbench/sessions"
  | "/knowledge/instructions"
  | "/knowledge/memory"
  | "/connections/software"
  | "/connections/sources/auth"
  | "/connections/sources/models"
  | "/connections/capabilities/skills"
  | "/connections/capabilities/mcp";

export type LegacyRoutePath =
  | "/agents"
  | "/sessions"
  | "/auth"
  | "/models"
  | "/skills"
  | "/mcp"
  | "/prompts"
  | "/memory";

export type PrimaryNavItem = Readonly<{
  id: PrimaryNavId;
  path: "/workbench" | "/knowledge" | "/connections";
  defaultRoute: CanonicalRoutePath;
  label: string;
}>;

/** Strictly 3 top-level desktop navigation destinations (#509). */
export const primaryNavigationItems = [
  {
    id: "workbench",
    path: "/workbench",
    defaultRoute: "/workbench",
    label: "工作台",
  },
  {
    id: "knowledge",
    path: "/knowledge",
    defaultRoute: "/knowledge/instructions",
    label: "资料与记忆",
  },
  {
    id: "connections",
    path: "/connections",
    defaultRoute: "/connections/software",
    label: "连接与能力",
  },
] as const satisfies readonly PrimaryNavItem[];

export type NavigationItem = Readonly<{
  id: PageId;
  path: CanonicalRoutePath;
  legacyPath: LegacyRoutePath;
  primaryNavId: PrimaryNavId;
  sectionId:
    | "sessions"
    | "instructions"
    | "memory"
    | "software"
    | "sources"
    | "capabilities";
  label: string;
  sectionLabel: string;
}>;

export const navigationItems = [
  {
    id: "sessions",
    path: "/workbench/sessions",
    legacyPath: "/sessions",
    primaryNavId: "workbench",
    sectionId: "sessions",
    label: "会话",
    sectionLabel: "会话",
  },
  {
    id: "prompts",
    path: "/knowledge/instructions",
    legacyPath: "/prompts",
    primaryNavId: "knowledge",
    sectionId: "instructions",
    label: "指令",
    sectionLabel: "指令",
  },
  {
    id: "memory",
    path: "/knowledge/memory",
    legacyPath: "/memory",
    primaryNavId: "knowledge",
    sectionId: "memory",
    label: "高级资料",
    sectionLabel: "高级资料",
  },
  {
    id: "agents",
    path: "/connections/software",
    legacyPath: "/agents",
    primaryNavId: "connections",
    sectionId: "software",
    label: "软件列表",
    sectionLabel: "软件列表",
  },
  {
    id: "auth",
    path: "/connections/sources/auth",
    legacyPath: "/auth",
    primaryNavId: "connections",
    sectionId: "sources",
    label: "账号与认证",
    sectionLabel: "来源与账号",
  },
  {
    id: "models",
    path: "/connections/sources/models",
    legacyPath: "/models",
    primaryNavId: "connections",
    sectionId: "sources",
    label: "模型配置",
    sectionLabel: "来源与账号",
  },
  {
    id: "skills",
    path: "/connections/capabilities/skills",
    legacyPath: "/skills",
    primaryNavId: "connections",
    sectionId: "capabilities",
    label: "Skills",
    sectionLabel: "能力与权限审计",
  },
  {
    id: "mcp",
    path: "/connections/capabilities/mcp",
    legacyPath: "/mcp",
    primaryNavId: "connections",
    sectionId: "capabilities",
    label: "MCP 服务",
    sectionLabel: "能力与权限审计",
  },
] as const satisfies readonly NavigationItem[];

/**
 * Typed workspace section slots exposed for #510+ feature integration without
 * introducing placeholder shells or duplicate registries.
 */
export const WORKSPACE_SECTION_SLOTS = {
  workbench: [
    {
      id: "sessions",
      label: "会话",
      path: "/workbench/sessions",
      pageId: "sessions",
    },
  ],
  knowledge: [
    {
      id: "instructions",
      label: "指令",
      path: "/knowledge/instructions",
      pageId: "prompts",
    },
    {
      id: "memory",
      label: "高级资料",
      path: "/knowledge/memory",
      pageId: "memory",
    },
  ],
  connections: [
    {
      id: "software",
      label: "软件列表",
      path: "/connections/software",
      pageId: "agents",
    },
    {
      id: "sources",
      label: "来源与账号",
      path: "/connections/sources/auth",
      panels: [
        {
          id: "auth",
          label: "账号与认证",
          path: "/connections/sources/auth",
          pageId: "auth",
        },
        {
          id: "models",
          label: "模型配置",
          path: "/connections/sources/models",
          pageId: "models",
        },
      ],
    },
    {
      id: "capabilities",
      label: "能力与权限审计",
      path: "/connections/capabilities/skills",
      panels: [
        {
          id: "skills",
          label: "Skills",
          path: "/connections/capabilities/skills",
          pageId: "skills",
        },
        {
          id: "mcp",
          label: "MCP 服务",
          path: "/connections/capabilities/mcp",
          pageId: "mcp",
        },
      ],
    },
  ],
} as const;

export const CANONICAL_PRIMARY_PATHS: readonly CanonicalRoutePath[] = [
  "/workbench",
  ...navigationItems.map((item) => item.path),
];

export type RouteFallbackReason = "unknown-target" | "unknown-route";

export const ROUTE_FALLBACK_COPY: Record<RouteFallbackReason, string> = {
  "unknown-target": "原链接中的目标软件或分区不存在，已为你回到工作台。",
  "unknown-route": "未找到对应的页面地址，已为你回到工作台。",
};

export function parseRouteFallbackReason(
  search: string,
): RouteFallbackReason | null {
  const value = new URLSearchParams(search).get("fallback");
  return value === "unknown-target" || value === "unknown-route" ? value : null;
}

export function resolveCanonicalPageId(pathname: string): PageId | null {
  if (pathname === "/workbench") return "sessions";
  return navigationItems.find((item) => item.path === pathname)?.id ?? null;
}

export function resolvePrimaryNavId(pathname: string): PrimaryNavId | null {
  if (pathname === "/workbench" || pathname.startsWith("/workbench/")) {
    return "workbench";
  }
  if (pathname === "/knowledge" || pathname.startsWith("/knowledge/")) {
    return "knowledge";
  }
  if (pathname === "/connections" || pathname.startsWith("/connections/")) {
    return "connections";
  }
  return null;
}

function isAgentCatalogId(value: string): value is AgentCatalogId {
  return AGENT_CATALOG_IDS.includes(value as AgentCatalogId);
}

function isAgentSection(value: string): value is AgentSection {
  return AGENT_SECTION_IDS.includes(value as AgentSection);
}

function isModelDirectoryId(value: string): value is ModelDirectoryId {
  return MODEL_DIRECTORY_IDS.includes(value as ModelDirectoryId);
}

function isPromptAppId(value: string): value is PromptAppId {
  return PROMPT_APP_IDS.includes(value as PromptAppId);
}

// Derive managed-auth software targets directly from #504's single software registry
// (keeping zod-backed managed-auth runtime parsers deferred out of the initial bundle).
const MANAGED_AUTH_SOFTWARE_IDS: readonly string[] = PRODUCT_DIRECTORY.filter(
  (entry) => entry.auth === "managed",
).map((entry) => entry.agentId);

function isManagedAuthConsumer(value: string): value is ManagedAuthConsumer {
  return value === "fyagent_proxy" || MANAGED_AUTH_SOFTWARE_IDS.includes(value);
}

function appendValidatedAgentReturn(
  target: URLSearchParams,
  rawSearch: string,
): void {
  const descriptor = agentReturnDescriptorFromManagementSearch(rawSearch);
  if (descriptor) {
    target.set("agentReturn", descriptor.agentId);
    target.set("agentSection", descriptor.section);
  }
}

function formatDestination(
  pathname: CanonicalRoutePath,
  params: URLSearchParams,
): string {
  const qs = params.toString();
  return qs ? `${pathname}?${qs}` : pathname;
}

const UNKNOWN_TARGET_FALLBACK = "/workbench?fallback=unknown-target";

/**
 * Pure, zero-write legacy bookmark resolver (#509 AC-B4).
 * Validates closed parameters against #504's single software registry and
 * falls back unknown targets to /workbench with an explicit closed reason.
 */
export function resolveLegacyRoute(
  pathname: string,
  search = "",
): string | null {
  const raw = new URLSearchParams(search);
  const next = new URLSearchParams();

  switch (pathname) {
    case "/agents": {
      const targets = raw.getAll("target");
      const sections = raw.getAll("section");
      const setups = raw.getAll("setup");
      const intent = raw.get("intent");

      if (targets.length > 1 || sections.length > 1 || setups.length > 1) {
        return UNKNOWN_TARGET_FALLBACK;
      }
      if (targets.length === 1) {
        if (!isAgentCatalogId(targets[0])) return UNKNOWN_TARGET_FALLBACK;
        next.set("target", targets[0]);
      }
      if (sections.length === 1) {
        if (!isAgentSection(sections[0])) return UNKNOWN_TARGET_FALLBACK;
        next.set("section", sections[0]);
      }
      if (setups.length === 1) {
        if (!isAgentCatalogId(setups[0])) return UNKNOWN_TARGET_FALLBACK;
        next.set("setup", setups[0]);
      }
      if (intent === "keep" || intent === "configure" || intent === "install") {
        next.set("intent", intent);
      }
      return formatDestination("/connections/software", next);
    }

    case "/auth": {
      const consumers = raw.getAll("consumer");
      const views = raw.getAll("view");
      const account = raw.get("account");

      if (consumers.length > 1 || views.length > 1) {
        return UNKNOWN_TARGET_FALLBACK;
      }
      if (raw.has("target")) {
        return UNKNOWN_TARGET_FALLBACK;
      }
      if (consumers.length === 1) {
        if (!isManagedAuthConsumer(consumers[0])) {
          return UNKNOWN_TARGET_FALLBACK;
        }
        next.set("consumer", consumers[0]);
      }
      if (views.length === 1) {
        if (views[0] !== "accounts" && views[0] !== "connections") {
          return UNKNOWN_TARGET_FALLBACK;
        }
        next.set("view", views[0]);
      }
      if (account && /^[\w:.-]{1,128}$/.test(account)) {
        next.set("account", account);
      }
      appendValidatedAgentReturn(next, search);
      return formatDestination("/connections/sources/auth", next);
    }

    case "/models": {
      const targets = raw.getAll("target");
      if (targets.length > 1) return UNKNOWN_TARGET_FALLBACK;
      if (targets.length === 1) {
        if (!isModelDirectoryId(targets[0])) return UNKNOWN_TARGET_FALLBACK;
        next.set("target", targets[0]);
      }
      appendValidatedAgentReturn(next, search);
      return formatDestination("/connections/sources/models", next);
    }

    case "/skills": {
      if (raw.has("target")) return UNKNOWN_TARGET_FALLBACK;
      appendValidatedAgentReturn(next, search);
      return formatDestination("/connections/capabilities/skills", next);
    }

    case "/mcp": {
      if (raw.has("target")) return UNKNOWN_TARGET_FALLBACK;
      appendValidatedAgentReturn(next, search);
      return formatDestination("/connections/capabilities/mcp", next);
    }

    case "/prompts": {
      const targets = raw.getAll("target");
      if (targets.length > 1) return UNKNOWN_TARGET_FALLBACK;
      if (targets.length === 1) {
        if (!isPromptAppId(targets[0])) return UNKNOWN_TARGET_FALLBACK;
        next.set("target", targets[0]);
      }
      appendValidatedAgentReturn(next, search);
      return formatDestination("/knowledge/instructions", next);
    }

    case "/memory": {
      if (raw.has("target")) return UNKNOWN_TARGET_FALLBACK;
      appendValidatedAgentReturn(next, search);
      return formatDestination("/knowledge/memory", next);
    }

    case "/sessions": {
      if (raw.has("target")) return UNKNOWN_TARGET_FALLBACK;
      return formatDestination("/workbench/sessions", next);
    }

    default:
      return null;
  }
}

export function softwareDestinationFromReturn(
  agentId: AgentCatalogId,
  section: AgentSection,
): string {
  return `/connections/software?target=${encodeURIComponent(agentId)}&section=${encodeURIComponent(section)}`;
}
