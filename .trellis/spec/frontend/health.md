# Retired Agent Health page

## 1. Scope / Trigger

Use this contract for old Health bookmarks, navigation, account summaries
and checks for removed native access. I19 retired the standalone Agent
Health page, its Port, DTO, query, collector, command, ACL and SELECT-only DAO.

## 2. Signatures

The remaining interface is [hash navigation](./navigation.md).
`resolveLegacyRoute("/health", "?agent=codex")` returns `null`. The router's
wildcard handles that path. `parseRouteFallbackReason(search)` accepts only
`"unknown-route"` or `"unknown-target"` and otherwise returns `null`.

## 3. Contracts

- Replace `#/health?agent=codex` with `#/workbench?fallback=unknown-route`.
  Discard the original query and show the standard unknown-page notice.
  Choosing 知道了 replaces the current entry with `#/workbench`.
  Resolving the old link performs no mutation or health
  lookup. Keep `/health` outside the navigation registry and page chunks.
- Account status comes from the Managed Auth summary. Installation,
  configuration, models, proxy circuit breaking, request logs, usage and
  diagnostics retain their domain owners and data. A connection count
  establishes neither installation nor remote request availability.
- Retirement removes the centralized cross-software view and its exact
  recent-request snapshot. It authorizes no deletion of source records and
  establishes no CPU, memory or startup gain. Retain historical acceptance
  records with their original versions. See
  [Quality Guidelines](./quality-guidelines.md) for startup budgets.

## 4. Validation & Error Matrix

| Hash | Expected destination |
| --- | --- |
| `#/health` or `#/projects` with any query | `#/workbench?fallback=unknown-route` |
| `#/agents` | `#/connections/software` |
| `#/agents?target=unknown` | `#/workbench?fallback=unknown-target` |
| `#/` | `#/workbench` without a notice |

## 5. Good / Base / Bad Cases

- **Good.** Back leaves the replaced bookmark without a redirect loop.
- **Base.** The workbench displays its normal task or project view with the
  unknown-page notice.
- **Bad.** Restoring a Health command, routing to the software directory,
  echoing the old query or interpreting the bookmark as a request to probe.

## 6. Tests Required

- `tests/renderer/app/router-shell.test.tsx` checks the destination, reason,
  visible notice and primary selection. Keep `get_agent_health` absent from
  the renderer ACL in `tests/renderer/platform/tauriAclContract.test.ts`.
- Run the retired bookmark case in `tests/browser/navigation-performance.spec.ts`
  against the production preview explicitly. Assert the workbench fallback,
  no 运行状态 link, no `health-page` and zero `get_agent_health` calls.
  If its title falls outside `production boots`, use the performance config
  directly. The regular Playwright project ignores `*-performance.spec.ts`.

## 7. Wrong vs Correct

- **Wrong.** Expect `#/agents` after opening a Health bookmark.
- **Correct.** Assert `#/workbench?fallback=unknown-route`, then dismiss the
  notice and verify `#/workbench` with no stale `agent` field.
