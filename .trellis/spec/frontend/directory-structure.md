# Renderer Directory Structure

## Scope and ownership

The product has one renderer. `src/index.html` statically loads `src/main.tsx`;
there is no alternative application, generation-prefixed root or offline HTML
generator. Vite serves development/automated fixtures over loopback HTTP and
builds the ordinary multi-chunk application into `dist`.

Key owners: `src/app/` (router, persistent outlet, error boundary), `src/pages/<route>/` (eight product routes), `src/widgets/app-shell/` (chrome and navigation), `src/shared/{ui,features,platform,codex-desktop}/` (visual controls, feature contracts/queries, browser/Tauri adapters, installer UI), `src/domain/` (React/Tauri-free parsing and serialization), and `src/dev/` (dev-only component lab). Test roots split into `tests/renderer/`, `tests/browser/`, `tests/domain/`, `tests/architecture/`, and `tests/desktop-acceptance/` (explicitly mock-only native acceptance fixtures).

`domain/codex-desktop` owns portable installer DTOs/parsers/version logic, not
the UI in `shared/codex-desktop`. Configuration presets and serialization rules
retained for native interoperability live under `domain/configuration`; these
are not a second user interface. Keep their existing protocol and persisted IDs.

## Placement contracts

Pages depend on their route and shared/domain modules, not application roots or
widgets. Widgets depend on shared and sibling widgets. Shared modules do not
import pages/widgets/app/dev. Domain modules never import React, Tauri, UI or
notification runtimes. Exact import checks live in
[Modular Boundaries](./modular-boundaries.md).

`shared/ui` owns visual controls and geometry. A control consuming FeaturePorts,
catalogues or notifications belongs to `shared/features/controls`, without a
reverse UI re-export. Split panes adapt the maintained resize library through
`shared/ui/split/vendor.ts`; pages supply constraints, never another drag engine.

Do not retain a `legacy` application as a cosmetic replacement for a versioned
tree. Move only still-needed pure contracts/tests, then remove retired runtime,
assets and dependencies. Update effective imports, assets, scripts, generated
tool documents and SPEC links. Archive prose/commit history records historical
facts; executable JSONL context references must point to the current contract.

## Verification and failure behavior

Root configuration placement (`config/` vs root `tsconfig.json` and `eslint.config.mjs`) is mechanically enforced by `tests/architecture/rootGovernance.test.ts` (see [Repository Layout](../backend/repository-layout.md)). Vitest projects separate renderer, portable contracts and local host-integration setup; browser/performance configs remain separate by purpose, and performance runs serially and never concurrent with the full compile gate.

The standard full gate is `mise run check` (fast focused checks: `mise run typecheck`, `mise run lint`, `mise run test:unit`); browser suites (`mise run test:browser`) and production bundle verification (`mise run build:renderer`) run as separate tasks outside `mise run check`. A move that
leaves unresolvable imports, an unscanned source role, stale job filters or an
invalid context reference fails the migration, even when one page still boots.

Good: preserve portable Codex parsing in `domain`, keep Tauri decoding in the
platform port, and retain its tests. Bad: rename the old shell to `legacy` or
delete its security assertions without an explicit retirement/replacement map.
