# chore(ci): split release.yml into reusable workflows (#442 Sub-item C)

## Context

Issue #442 Sub-item A (`tests/hdiutilRetry.test.ts` timeouts) already landed in PR #524 (`0e0d8b89c`).
This task implements **Sub-item C**: modularizing `.github/workflows/release.yml` (~2,900 lines) into focused reusable workflows while preserving every fail-closed release security invariant.

Note: Sub-item B (SSH first-time host SHA-256 fingerprint confirmation) is handled in a sibling orthogonal PR.

## Requirements

1. **Step 1 — Upgrade `tests/releaseWorkflow.test.ts` first**: extend the YAML loader/helpers so assertions inspect the full local call graph (`.github/workflows/release.yml` plus every referenced local `./.github/workflows/_reusable-*.yml`) without weakening, skipping, or deleting any existing fail-closed assertion.
2. **Step 2 — Split `.github/workflows/release.yml` into reusable workflows**:
   - `_reusable-build-macos.yml`
   - `_reusable-build-windows.yml`
   - `_reusable-verify-sign.yml`
   - `_reusable-publish.yml`
   Keep `release.yml` as the thin orchestration entrypoint preserving exact job IDs/needs/outputs semantics, runner pinning, full commit-SHA pinned Actions, `secrets:` least-privilege isolation (never pass signing secrets to preflight/verify/seal jobs), `permissions:` least privilege, concurrency groups, `formal-repair` rules, and offline-admission invariants.
3. Update `.trellis/spec/backend/github-release-workflow.md` to document the modular workflow file layout (and keep any spec/contract references aligned with `mise run check:contracts`).
4. Double-check any other repository script/test that directly reads `.github/workflows/release.yml` (e.g., `scripts/release/**`, `tests/windowsFormalOfflineAdmission.test.ts`, `tests/devRelease*.test.ts`, `scripts/tasks/**`) and keep them consistent and fail-closed.

## Acceptance Criteria

- [ ] `.github/workflows/release.yml` delegates to `_reusable-build-macos.yml`, `_reusable-build-windows.yml`, `_reusable-verify-sign.yml`, and `_reusable-publish.yml`.
- [ ] `tests/releaseWorkflow.test.ts` loads the full local reusable workflow call graph and every assertion passes without weakening security invariants.
- [ ] `mise run release:check` passes completely.
- [ ] `mise run check:contracts` (via prearchive gate while active, then canonical post-archive) passes.
- [ ] `.trellis/spec/backend/github-release-workflow.md` matches the final modular layout.
- [ ] Zero concrete workstation paths anywhere in modified or task files.
