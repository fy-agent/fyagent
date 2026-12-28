# refactor(models): single-source vendorRegistry for active ProviderPresets (#441)

## Context

Issue #441 Steps 1 and 2 already landed in PR #524 (`0e0d8b89c`):
- Golden snapshot lock: `tests/domain/presets/presetEquivalenceSnapshot.test.ts`
- Dead files removed: `claudeDesktopProviderPresets.ts`, `grokBuildProviderPresets.ts`, `geminiProviderPresets.ts`, `universalProviderPresets.ts`

Remaining scope to close #441: **Step 3 — cross-platform vendor metadata single-sourcing**.

## Requirements

1. Create `src/domain/configuration/presets/vendorRegistry.ts` holding canonical shared vendor metadata (vendor ID, display name, website URL, API key docs URL, icon, icon color, category/search aliases, etc. as actually repeated across the 5 active preset files).
2. Refactor the 5 active preset files (`claudeProviderPresets.ts`, `codexProviderPresets.ts`, `opencodeProviderPresets.ts`, `openclawProviderPresets.ts`, `hermesProviderPresets.ts`) to project shared vendor fields from `vendorRegistry.ts` while keeping each client's protocol-specific fields and default models cleanly declared per file.
3. Preserve **100% byte-for-byte / SHA-256 equivalence** of all exported preset arrays and `presetModelMetadata` lookups against `tests/domain/presets/presetEquivalenceSnapshot.test.ts` without modifying any snapshot expectation.
4. Keep `src/domain/**` pure (no `@tanstack/react-query`, no `window.*`, no React imports).

## Acceptance Criteria

- [x] `src/domain/configuration/presets/vendorRegistry.ts` consolidates shared overlapping vendor metadata across the 5 active preset files (93 canonical vendors, 431/454 records, -927 net lines).
- [x] `tests/domain/presets/presetEquivalenceSnapshot.test.ts` passes **unchanged** with zero drift (9/9).
- [x] `mise run typecheck`, `mise run lint`, `mise run format:check`, and preset/architecture suites pass (note: full `userFacingCopy.test.ts` has 3 pre-existing Rust `"对账"` strings from PR #537/#491 in `session_usage*.rs`).
- [x] `mise exec -- pnpm build:renderer` passes `verify-route-chunks` (`initial JS 661,263 B` and `providerApi 26,097 B` unchanged; `ProviderModesPanel` is `101,195 B` raw / `+0.61 kB` gzip vs `99,778 B` baseline due to Rollup retaining cross-module `const` declarations for the single bundled preset array — tracked under `180 KiB` route budget).
- [x] Zero concrete workstation paths anywhere in modified or task files.
