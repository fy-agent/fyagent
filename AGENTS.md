<!-- TRELLIS:START -->
# Trellis Instructions

These instructions are for AI assistants working in this project.

This project is managed by Trellis. The working knowledge you need lives under `.trellis/`:

- `.trellis/workflow.md` — development phases, when to create tasks, skill routing
- `.trellis/spec/` — package- and layer-scoped coding guidelines (read before writing code in a given layer)
- `.trellis/workspace/` — per-developer journals and session traces
- `.trellis/tasks/` — active and archived tasks (PRDs, research, jsonl context)

If a Trellis command is available on your platform (e.g. `/trellis:finish-work`, `/trellis:continue`), prefer it over manual steps. Not every platform exposes every command.

If you're using Codex or another agent-capable tool, additional project-scoped helpers may live in:
- `.agents/skills/` — reusable Trellis skills
- `.codex/agents/` — optional custom subagents

Managed by Trellis. Edits outside this block are preserved; edits inside may be overwritten by a future `trellis update`.

<!-- TRELLIS:END -->

## Repository Guardrails & Verification

- **Authority & Boundaries**: Rust (`src-tauri/src/`) owns filesystem transactions (`config::atomic_write`), SQLite (`database/dao/**`), secrets, network, and processes; the single React renderer (`src/`) submits closed semantic IDs via `src/shared/platform/**` ports and verifies authoritative readback where contracts require it.
- **Rust File Size Gate**: Follow `.trellis/spec/backend/rust-file-size.md` and `tests/architecture/rustFileSizeGuardrail.test.ts`: every new `.rs` file MUST stay `<= 1,000` physical lines (aim for 300–600 lines per production submodule), legacy `> 1,000`-line files are strictly frozen by downward ratchet (never raise `maxLines` or dump new code/tests into bloated monoliths; split via private sibling submodules + `tests/` and tighten/remove ratchet entries).
- **UI & Copy**: Product UI is Simplified Chinese written from the user's task (outcome, uncertainty, next step). `UserFacingError` is reserved for locally validated static/safe display text—never constructed in `src/shared/platform/**` or wrapped around raw `error.message`.
- **Verification**:
  - Fast frontend check: `mise run typecheck && mise run lint && mise run test:unit`
  - Fast Rust check: `mise run rust:fmt:check && mise run rust:clippy && mise run rust:test`
  - Full repository gate: `mise run check`
