# Renderer Navigation and Persistent Route Contract

## 1. Scope / Trigger

Read this before changing hash routes, workspace controls, bookmarks,
initial loading, readiness, persistent views, leave confirmation or Agent
return state. Follow [Session Keyboard](./session-keyboard.md) for localized
shortcuts and [Renderer Window Shell and Interaction](./window-shell.md) for
window presentation, selection geometry and motion.

- `src/shared/config/navigation.ts` owns destinations, page metadata, section
  slots and the closed bookmark resolver. `src/app/router.tsx` registers
  canonical routes and replacement redirects inside `FeatureProvider` and
  `AppShell`.
- `src/main.tsx` and `src/app/primaryPages.tsx` own startup and cached loaders.
  `src/app/PersistentPrimaryOutlet.tsx` owns the home import, section links,
  visited pages and fallback notices. `src/pages/agents/WorkbenchHome.tsx`
  selects the task or project view.
- `src/widgets/app-shell/` owns desktop navigation and `useNavDestinations`.
  `src/shared/ui/` owns `PersistentSurface`, `usePersistentSearchParams` and
  `PrimaryBlocker`. `src/shared/features/agent-navigation.ts` owns Agent returns.
- `src/shared/platform/useFrontendReady.ts` gates the lifecycle signal.
  `scripts/verify-route-chunks.mjs` checks built assets. See
  [Quality Guidelines](./quality-guidelines.md) for production browser gates.

## 2. Signatures

Use the exported types and registries in `navigation.ts`. Each `NavigationItem`
has a `PageId`, canonical path, legacy path, primary owner, section ID, page
label and section label. The path and ID sets appear in the table below.

```ts
type PrimaryNavId = "workbench" | "knowledge" | "connections";
type RouteFallbackReason = "unknown-target" | "unknown-route";

resolveCanonicalPageId(pathname: string): PageId | null
resolvePrimaryNavId(pathname: string): PrimaryNavId | null
resolveLegacyRoute(pathname: string, search?: string): string | null
parseRouteFallbackReason(search: string): RouteFallbackReason | null
softwareDestinationFromReturn(agentId: AgentCatalogId, section: AgentSection): string
createAppRouter(): ReturnType<typeof createHashRouter>
initialPrimaryPageId(hash: string): PageId
preloadInitialPrimaryRoute(hash: string): Promise<void>
prefetchPrimaryRoutes(): void
useFrontendReady(ready?: boolean): void
signalFrontendReady(): Promise<void>
emitFrontendDeeplinkReady(): Promise<void>
PersistentPrimaryOutlet(): JSX.Element
PersistentSurface(props: {
  active: boolean;
  children: ReactNode;
  className?: string;
}): JSX.Element
usePersistentVisibility(): boolean
usePersistentSearchParams(): {
  visible: boolean;
  searchParams: URLSearchParams;
  setSearchParams: SetURLSearchParams;
}
useStickyVisibleValue<T>(visible: boolean, explicit: T | null, fallback: T): T
usePrimaryBlocker(rule: boolean | BlockerFunction): ReturnType<typeof useBlocker>
usePrimaryNavigationOrigin(): (element: HTMLElement, destination: string) => void
usePrimaryBlockerOrigin(): DialogOriginRef
```

Agent returns have a single shape.

```ts
type AgentReturnDescriptor = Readonly<{
  agentId: AgentCatalogId;
  section: AgentSection; // "models" | "skills" | "mcp" | "prompts"
}>;

agentReturnPath(descriptor: AgentReturnDescriptor): string
agentReturnDescriptorFromSearch(search: string): AgentReturnDescriptor | null
agentReturnDescriptorFromManagementSearch(search: string): AgentReturnDescriptor | null
appendAgentReturnToPath(path: string, descriptor: AgentReturnDescriptor): string
```

## 3. Contracts

### Destinations, pages and workspace sections

`primaryNavigationItems` declares three top-level links. 工作台 defaults to
`/workbench`, 资料与记忆 to `/knowledge/instructions` and 连接与能力 to
`/connections/software`. `navigationItems` contains eight feature pages.
`CANONICAL_PRIMARY_PATHS` adds the independent workbench home for nine paths.
The old `navigationGroups` and auxiliary Memory grouping are retired.

| Page ID | Legacy path | Canonical path | Primary owner | Visible page |
| --- | --- | --- | --- | --- |
| Home (separate) | — | `/workbench` | `workbench` | 项目 / 处理文字 |
| `sessions` | `/sessions` | `/workbench/sessions` | `workbench` | 会话 |
| `prompts` | `/prompts` | `/knowledge/instructions` | `knowledge` | 指令 |
| `memory` | `/memory` | `/knowledge/memory` | `knowledge` | 高级资料 |
| `agents` | `/agents` | `/connections/software` | `connections` | 软件列表 |
| `auth` | `/auth` | `/connections/sources/auth` | `connections` | 账号与认证 |
| `models` | `/models` | `/connections/sources/models` | `connections` | 模型配置 |
| `skills` | `/skills` | `/connections/capabilities/skills` | `connections` | Skills |
| `mcp` | `/mcp` | `/connections/capabilities/mcp` | `connections` | MCP 服务 |

`WORKSPACE_SECTION_SLOTS` groups Auth and Models under 来源与账号 and Skills
and MCP under 能力与权限审计. `WorkspaceSubNav` adds 项目 and 处理文字 to
the workbench session link. `resolvePrimaryNavId` uses path prefixes for
selection. Use the exact canonical list to validate a route.

At home, `view=projects` and `view=task` explicitly select a view. Without
either value, wait for the guide query to settle before marking a section
current. The saved value `pending` selects the task. A dismissed guide or
unavailable guide state selects projects. Keep project-scoped task state
separate when the active project changes.

### Replacement and compatibility

- Browser and Tauri use `createHashRouter`. The index redirects to
  `/knowledge/instructions?view=persona` with history replacement. Preload
  the prompts route for an empty hash. The persona home has a horizontal
  header with a workbench link, while a plain instructions URL keeps the
  existing library. The home owns local search and its keyboard shortcut.
  The other views retain the global command shortcut.
  Canonical matches normalize case and trailing slashes with replacement and
  retain the search string for feature-owned validation. `__dev/ui-lab` stays
  lazy and restricted to `import.meta.env.DEV`.
- For the eight old paths, normalize the pathname and use `resolveLegacyRoute`.
  The prefixes `/knowledge`, `/connections`, `/connections/sources` and
  `/connections/capabilities` reuse the `/prompts`, `/agents`, `/auth` and
  `/skills` resolvers respectively. Use the same mapping for initial preload.
  Rebuild the search from reviewed fields. Replace the old history entry so
  Back can leave the destination. Resolving a bookmark performs zero writes.
- On `/agents` allow at most one each of `target` and `setup` from
  `AGENT_CATALOG_IDS` and `section` from `AGENT_SECTION_IDS`. Keep the first
  `intent` only if it is `keep`, `configure` or `install`. An intent selects
  UI context and grants no permission to install or configure.
- On `/auth` allow at most one `consumer` and one `view`. Consumers are
  `fyagent_proxy` and entries with `auth === "managed"` in `PRODUCT_DIRECTORY`.
  Views are `accounts` and `connections`. Keep the first `account` only if it
  matches `/^[\w:.-]{1,128}$/`. Keep runtime Managed Auth parsers deferred.
- On `/models` and `/prompts` allow one optional `target` from
  `MODEL_DIRECTORY_IDS` and `PROMPT_APP_IDS` respectively. Any `target` on
  `/auth`, `/skills`, `/mcp`, `/memory` or `/sessions` is invalid.
- Invalid or duplicate constrained selectors lead to `unknown-target`.
  Unsupported `intent`, malformed `account` and malformed return tuples are
  dropped. The six management paths retain a valid return tuple. `/sessions`
  drops all remaining fields.
- Unrecognized paths, including retired `/projects` and [`/health`](./health.md),
  redirect to `/workbench?fallback=unknown-route` with history replacement.
  Home displays a `ROUTE_FALLBACK_COPY` notice only for a recognized first
  `fallback` value. Never echo raw paths or arguments. 知道了 replaces the
  current entry with `/workbench` without the reason.

### Startup and readiness

1. Initialize appearance. `initialPrimaryPageId` separates the query from the
   hash path, normalizes the path and resolves canonical or migrated IDs.
   `resolveCanonicalPageId("/workbench")` returns `"sessions"` for loader
   compatibility. The root, unknown paths and invalid old targets also warm
   Sessions. Only the router determines the visible destination.
2. Await one cached loader with `preloadInitialPrimaryRoute` before creating
   the router. After scheduling the root render, `prefetchPrimaryRoutes` warms
   all eight literal `pages/<id>/Page` imports through those same promises.
   Prefetch alone never mounts a view or starts a feature query. A rejected
   loader clears only its cached promise. Optional warm-up absorbs the error
   so a later visit can retry.
3. `PersistentPrimaryOutlet` lazy-loads `pages/agents/WorkbenchHome.tsx`
   separately and remembers its first visit independently of the page set.
   A direct home visit renders the home surface. Warming Sessions alone
   cannot select the session list or signal readiness.
4. Initial preload failure renders `RootError`. Child route failures use the
   boundary inside the shell. The usable error surface offers 重新加载界面
   and signals readiness. Shell chrome and loading placeholders never signal.

`useFrontendReady(ready = true)` requires a committed, persistently visible
surface. `CommittedPrimaryPage` handles the six page IDs with usable local
controls at commit. The other readiness owners have explicit conditions.

| Owner | Earliest usable commit |
| --- | --- |
| Auth | The overview query has left its initial pending state. |
| Software | Catalog and the applicable guide decision have settled. The page signals if the guide is hidden or the catalog is empty. A displayed guide signals for itself. |
| Workbench task | `FirstUseGuide` signals on commit. Home may signal the retry UI once catalog and project have settled and the project read failed or there are no available catalog entries. |
| Workbench projects | `ProjectHome` requires `active && !loading`. |

Native startup reads for the guide, catalog and first targetless project
view have a 3 s deadline. The existing catalog query may retry once.
Discard late replies before committing state. Keep write receipts and
post-write readback outside this deadline. Show the existing retry surface
when the project or catalog is unavailable. A missing guide decision falls
back to projects without persisting dismissal.

A valid Software `target` or `setup` bypasses guide presentation. Keep the
directory scan inactive while hidden, waiting on the guide decision or
displaying the guide. See [First-use Guide](./first-use-guide.md).

Decode marked `img[data-fy-startup-image]` assets only for same-origin or
data URLs. Skip hidden, inert, lazy or undecodable images. Decode failure
must allow reveal. Ignore stale completion after cleanup. Avoid waiting for
animation frames, native window visibility or a fixed delay in a hidden
WebView. `signalFrontendReady` caches a single promise per renderer. The
native adapter emits `frontend-deeplink-ready` without a payload. Browser
mode resolves locally. A failed signal logs a fixed diagnostic. The native
host owns recovery and actual window visibility. Readiness establishes no
account validity, remote access or completion of optional background queries.

### Persistent primary pages

- Memoize `CommittedPrimaryPage` by stable page ID. A parent route change
  alone must not re-render a hidden page by creating fresh JSX. Context,
  Query state, visibility and local state can still update it.
- Keep visited surfaces mounted across canonical switches so drafts survive
  within the outlet. Keep nested project and task surfaces isolated. A reload
  or a redirect outside the persistent outlet may replace that tree.
- An inactive `PersistentSurface` is `hidden`, `aria-hidden` and `inert` and
  blurs a focused descendant. `usePersistentVisibility` combines local and
  ancestor visibility. Gate active-only polling, observers, scans and focus
  refetches on that value.
- `usePersistentSearchParams` returns the last visible query while hidden
  and ignores hidden writes. `useStickyVisibleValue` recalls the last explicit
  valid selection when a field is omitted. New valid visible input wins.

### Sidebar and route blocking

- `SideNavigation` derives one `aria-current="page"` link within the primary
  set from the URL. Section and panel sets have their own current items.
  系统与安全 and the theme control are actions outside the route table.
- Keep accessible names in `wide` and `icon-rail`. In `compact-menu` use
  `CompactNavMenuDialog` with focus on the active link or first available
  link. Close after navigation or when leaving compact mode. Restore focus
  to a live control on dismissal across layout changes.
- Arrow Up/Down wrap through available controls including eligible footer
  controls. Home/End select the first/last. Exclude hidden, inert and
  aria-hidden descendants. Leave Alt, Ctrl and Meta combinations alone.
- `PrimaryBlockerProvider` owns one router blocker. `usePrimaryBlocker`
  registers a feature rule, disables it while hidden and unregisters on
  cleanup. Preserve proceed/reset behavior. Consume a captured sidebar
  intent once on the next transition. Only a blocked exact pathname plus
  search match can supply a confirmation origin. History, native and
  programmatic transitions without a match use neutral presentation.
  See [Dialog Lifecycle](./dialog-lifecycle.md).

### Closed Agent return flow

- `agentReturnDescriptorFromSearch` accepts exactly two unique keys on the
  software page, `target` and `section`. Both must be present and valid.
  This is stricter than migrating an old directory bookmark.
- `agentReturnDescriptorFromManagementSearch` accepts one `agentReturn` and
  one `agentSection` alongside route-owned fields. `appendAgentReturnToPath`
  sets both encoded keys while preserving destination fields. Ignore an
  invalid tuple in full. Never carry a caller-supplied URL, command, secret,
  history object or opaque JSON as return state.
- `useNavDestinations` carries a valid descriptor into Knowledge and
  reconstructs the canonical Software destination from another page via
  `softwareDestinationFromReturn`. Workbench uses its default route.
  `agentReturnPath` still emits the compatible `/agents?target=…&section=…`
  alias for existing callers. The router migrates that alias.

## 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Empty or root hash | Replace with `/knowledge/instructions?view=persona` without a notice. |
| `#/projects`, `#/health?agent=codex` or an unknown route | Replace with `/workbench?fallback=unknown-route` and drop the old query. |
| `#/models?target=unknown` or `#/connections/sources?target=codex` | Replace with `/workbench?fallback=unknown-target`. |
| `#/agents?target=codex&intent=other` | Replace with `/connections/software?target=codex`. |
| Unknown `fallback` value | Show no fallback notice. |
| Duplicated or incomplete management return | Drop both return fields. Preserve independently valid route fields. |
| Missing loader, shared route entry file or an eager deferred entry | Fail the relevant registry or manifest checks. |
| Optional prefetch fails | Leave the visible page alone and permit a loader retry. |
| Initial module or active child fails | Show the reload action and signal the committed error surface. Keep the shell for child errors. |
| Hidden page receives focus, query or navigation events | Retain its draft and snapshot. Suppress active work, URL writes and hidden focus. |
| Visible feature blocks leaving | Wait for explicit proceed/reset. Never reuse an unrelated confirmation origin. |

## 5. Good / Base / Bad Cases

- **Good.** An Agent opens MCP with `{ agentId: "workbuddy", section: "mcp" }`.
  Knowledge can carry that pair. Connections returns to
  `/connections/software?target=workbuddy&section=mcp`.
- **Base.** A Models draft remains intact after switching to Skills and back
  within the persistent outlet. Hidden Models cannot rewrite the Skills URL.
- **Bad.** Building an import path from a hash, starting a query on prefetch,
  signaling readiness from a spinner, or restoring an arbitrary `returnTo`
  bypasses a contract above.

## 6. Tests Required

- `tests/renderer/app/router-shell.test.tsx` and
  `tests/renderer/app/shellNavigation509.test.tsx`
  cover root, canonical and fallback matching, selected controls, redirects,
  Back without loops or implicit writes, prefix preloads, child errors,
  compact focus, draft retention and hidden query isolation.
- `tests/renderer/app/architecture.test.ts` checks literal imports, Renderer
  boundaries and the development-only UI Lab. Keep the eight-loader check
  separate from the nine dynamic page entries checked by
  `tests/renderer/scripts/verify-route-chunks.test.ts`.
- `tests/renderer/widgets/app-shell/SideNavigation.test.tsx` covers three
  primary links, return preservation, accessible names and keyboard movement.
  `tests/renderer/features/agentNavigation.test.ts` covers exact tuples,
  malformed inputs, destination query preservation and encoded return paths.
- `tests/renderer/shared/usePersistentSearchParams.test.tsx` covers hidden
  reads/writes, reactivation and sticky selections. Keep single-use origin
  tests in `tests/renderer/shared/PrimaryBlockerOrigin.test.tsx` and feature
  cases for proceed/reset, cleanup and multiple registrations.
- Under `tests/renderer/platform/` run `frontendReady.test.tsx`,
  `lifecycle.native.test.ts` and `lifecycle.browser.test.ts` for visibility,
  artwork, duplicate signals, the exact native event and browser behavior.
- Run the focused cases, `mise run check:contracts`, the built manifest
  verifier and the production browser checks in
  [Quality Guidelines](./quality-guidelines.md). Use `tests/browser/shell.spec.ts`
  and affected feature flows for real hash navigation and persistence.
  Browser fixtures cannot establish native WebView behavior.

## 7. Wrong vs Correct

Avoid dynamic paths and unchecked return strings.

```ts
const Page = lazy(() => import(`../pages/${route}/Page`));
const returnTo = new URLSearchParams(location.search).get("returnTo");
navigate(returnTo ?? "/agents");
```

Select a registered feature and reconstruct its closed destination.

```ts
const Page = primaryPages[item.id]; // closed literal loader registry
const descriptor = agentReturnDescriptorFromManagementSearch(location.search);
navigate(
  descriptor
    ? softwareDestinationFromReturn(descriptor.agentId, descriptor.section)
    : "/connections/software",
);
```

Avoid effects that write to a different visible route.

```ts
useEffect(() => setSearchParams({ target: selected }), [selected]);
// runs while the keep-alive page is hidden and rewrites another route
```

Use the visibility-aware snapshot and setter.

```ts
const { visible, searchParams, setSearchParams } = usePersistentSearchParams();
// hidden pages see their snapshot; the setter is inert until visible
```
