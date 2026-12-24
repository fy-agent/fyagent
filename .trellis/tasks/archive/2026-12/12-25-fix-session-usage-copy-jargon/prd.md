# fix(copy): replace pre-existing 对账 jargon in session_usage*.rs

## Context

PR #537 (`440ab70ed`, #491) touched only `src-tauri/**`, so `Classify Changes` skipped `Frontend Checks` and three internal `"对账"` strings landed on `main`, breaking `tests/renderer/app/userFacingCopy.test.ts` on subsequent PRs touching frontend or workflow files.

## Requirements

1. Replace the 3 `"对账"` error strings in:
   - `src-tauri/src/services/session_usage.rs:2238`
   - `src-tauri/src/services/session_usage_gemini.rs:1989`
   - `src-tauri/src/services/session_usage_grokbuild.rs:11791`
2. Update the 2 matching test assertions in `src-tauri/src/services/session_usage_grokbuild.rs:27864, 27888`.
3. Reseal `src-tauri/src/services/session_usage_grokbuild.rs` in `scripts/tasks/supported-platform-structure-assets.json`.

## Acceptance Criteria

- [x] `tests/renderer/app/userFacingCopy.test.ts` passes (11/11).
- [x] `mise run rust:fmt:check` and `supported-platform:check` pass (3,984 files).
- [x] Zero concrete workstation paths.
