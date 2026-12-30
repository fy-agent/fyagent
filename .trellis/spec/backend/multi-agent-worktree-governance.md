# Multi-Agent Sprint and Worktree Governance Contract

## 1. Scope / Trigger

Read this contract before orchestrating parallel Git worktrees, delegating
implementation or verification across heterogeneous AI agents/subagents, running
zero-context red-team static audits, or tearing down temporary worktrees that
share repository junctions or build caches.

This contract complements [Development Environment](./development-environment.md),
[Repository Task Runner](./task-runner-contract.md),
[Trellis Direct-Session Prearchive Gate](./trellis-prearchive-gate.md), and
[GitHub Merge Governance](./github-merge-governance.md). Those owners remain
authoritative for toolchain locks, canonical `mise run` tasks, prearchive
exclusions, and Merge Queue admission.

## 2. Signatures

```text
Worktree layout:
  main checkout     : <parent-dir>/<repo>            (branch: main)
  isolated worktree : <parent-dir>/<repo>-wt-<issue> (branch: fix|feat|chore/...)

Windows shared .venv junction teardown order (mandatory):
  1. cmd /c rmdir "<worktree-path>\.venv"
  2. verify <main-checkout>\.venv\Scripts\python.exe still exists
  3. git -C "<main-checkout>" worktree remove "<worktree-path>" (or remove dir)
  4. git -C "<main-checkout>" worktree prune

Outer-seal Rust build environment (Windows multi-worktree disk & cache safety):
  CARGO_INCREMENTAL=0
  CARGO_BUILD_JOBS=2
  unset NODE_PATH, NODE_OPTIONS
  # Forbidden overrides: CARGO_PROFILE_*_DEBUG, CARGO_TARGET_DIR

Red-team convergence circuit breaker:
  max_non_decreasing_passes = 3
  monolith_split_threshold  = 3000 lines per .rs unit
```

## 3. Contracts

### Orthogonal worktree isolation and rolling teardown

- Concurrent multi-issue sprints assign one isolated Git worktree and branch per
  orthogonal issue after confirming zero file-ownership overlap with open PRs.
- If a temporary worktree mounts a Windows directory junction (or POSIX symlink)
  pointing to the main checkout's `.venv`, teardown **must** unmount the
  reparse point first (`cmd /c rmdir "<worktree-path>\.venv"` on Windows,
  `rm "<worktree-path>/.venv"` on POSIX) and verify the main checkout's managed
  Python executable remains intact before removing the worktree directory.
  Recursive deletion across a live `.venv` junction is forbidden because tools
  that traverse reparse points can wipe the shared uv environment.
- Tear down each temporary worktree immediately after its PR enters `main`
  rather than holding multiple Rust `target/` trees until sprint end.

### Two-tier local Rust verification funnel and module decomposition

- **Inner editing loop**: validate syntax, types, Clippy lints, and the single
  narrowest test filter first to keep iteration latency bounded before running
  full cold-link suites.
- **Outer seal gate**: before final red-team sign-off or PR handoff, run with
  `CARGO_INCREMENTAL=0`, `CARGO_BUILD_JOBS=2`, and cleared `NODE_PATH` /
  `NODE_OPTIONS`, covering `supported-platform:check`, `rust:fmt:check`,
  `rust:clippy`, all affected `rust:test` filters, and `check:contracts`. Never
  override `CARGO_PROFILE_*_DEBUG` or `CARGO_TARGET_DIR` (see
  [Repository Task Runner](./task-runner-contract.md)).
- Keep production state machines modular (`parser`, `ledger/state`, `planner`,
  `tests`). When a single `.rs` file approaches or exceeds ~3,000 lines, split
  it into focused submodules instead of accumulating multi-phase state tables
  and dozens of test harnesses in one translation unit.

### Zero-context red-team threat boundary and 3-pass circuit breaker

- Implementation and blind red-team verification should cross model families
  with zero shared conversation context and strictly read-only repository access
  for the auditor.
- Every red-team audit prompt must state the **production input-domain
  contract** explicitly (for example: append-only client session logs, crash
  tail truncation, 30-day archive/prune rescan, and SSE stream EOF truncation)
  so real accounting/security defects are separated from synthetic out-of-domain
  file-tampering puzzles.
- **3-Pass Divergence Circuit Breaker**: track `(P0, P1, P2)` counts across
  passes. If total P0/P1/P2 findings fail to decrease strictly across **2–3
  consecutive passes** (e.g., `N -> >= N`) or point patches introduce cross-phase
  interactions:
  1. **Stop point-patching immediately**; do not run an unbounded pass loop.
  2. Either pause to replace fragmented phase maps with one canonical state
     machine/ledger, or—when `0 P0` remain, original acceptance criteria are
     closed, and all executable local/contract gates are 100% green—escalate to
     land the verified fix and track the structural state-machine unification in
     a dedicated follow-up issue.

### Tiered agent delegation and one-shot timer re-arming

- Pair high-reasoning models (for issue triage, worktree partitioning, core
  state-machine design, and bounded 1–2 pass cross-family audits) with
  high-throughput execution models (for Clippy/test cleanup, structure-asset
  resealing, Trellis archiving, PR/Issue authoring, Merge Queue monitoring, and
  rolling worktree cleanup).
- **Reactive Wakeup & One-Shot Timer Rule**: subagents waiting on external
  asynchronous state (GitHub Actions or Merge Queue) must never use shell
  `sleep` polling loops, and must **arm a fresh one-shot `schedule` timer in
  the same turn before ending every waiting turn**. Once a prior one-shot timer
  fires, ending the wakeup turn with text alone ("waiting 5 more minutes...")
  without calling `schedule` strands the subagent in `idle`.
- When Merge Queue ejects a PR due to hosted runner acquisition timeout (`0`
  executed steps / `cancelled`) while PR checks are green, re-enqueue the exact
  reviewed head SHA without mutating history or merge settings.
- Never include concrete workstation paths (`<drive>:\Users\<username>\...`,
  `/Users/<username>/...` replaced with real usernames, or local checkout roots)
  in GitHub Issue/PR bodies, commit messages, or tracked Trellis artifacts.

## 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Worktree removal starts while `<worktree>/.venv` junction is still mounted | Stop; unmount `.venv` reparse point first and verify main `.venv` interpreter before removal. |
| Red-team P1/P2 count stays flat or grows across 2–3 consecutive passes | Trigger circuit breaker; halt point-patching and escalate structural refactor vs tracked follow-up split. |
| Subagent ends a CI / Merge Queue wait turn without arming `schedule` | Orchestration bug (`idle` stall); require a fresh `schedule` call in every waiting turn. |
| Shell `sleep` / `Start-Sleep` loop used to poll CI or background tasks | Forbidden; use reactive background notifications or `schedule`. |
| `CARGO_TARGET_DIR` or `CARGO_PROFILE_*_DEBUG` overridden during verification | Forbidden by task-runner guardrails; keep canonical target/profile settings. |
| Concrete device-local path written into tracked spec, Trellis archive, or PR/Issue | Fails `repositoryWorkstationPathContract` / review hygiene; replace with repo-relative paths. |
| Merge Queue runner times out before step execution (`cancelled`, 0 steps) | Re-enqueue exact reviewed head SHA via `--auto --match-head-commit`; never use `--admin`. |

## 5. Good / Base / Bad Cases

- **Good:** four orthogonal issues run in isolated worktrees; high-reasoning
  agents design and cross-audit within a bounded 1–2 pass threat model; an
  execution agent clears Clippy/gates, arms `schedule` on each Merge Queue check,
  unmounts `.venv` via `cmd /c rmdir` immediately after each merge, and reclaims
  tens of GiB cleanly.
- **Base:** a second red-team pass surfaces diverging synthetic file-rewrite
  combinations (`0 P0`, all 500+ targeted tests and contracts green); the agent
  halts Pass-3+ point-patching, presents options, files a repo-relative
  origin-ledger refactor issue, and merges the verified PR cleanly.
- **Bad:** run 10+ point-patch passes until a single `.rs` file reaches ~30k
  lines; recursively delete a worktree with a mounted `.venv` junction; end a
  CI-monitoring turn without re-arming a one-shot `schedule` timer; or leak
  workstation paths into tracked docs/issues.

## 6. Tests Required

- `tests/repositoryWorkstationPathContract.test.ts` and `mise run check:contracts`
  verify zero device-local user/checkout paths across tracked specs and archived
  Trellis tasks.
- Before and after every worktree teardown on Windows, assert
  `<worktree>\.venv` is absent, `<main-checkout>\.venv\Scripts\python.exe`
  exists, `git worktree list` contains only active worktrees, and
  `mise run env:check` / `mise run check:contracts` remain green on `main`.
- Every merged PR satisfies [GitHub Merge Governance](./github-merge-governance.md):
  archived Trellis task, post-archive `check:contracts`, green `CI / Required`
  on `merge_group`, two-parent merge commit on `main`, and clean `git status`.

## 7. Wrong vs Correct

### Wrong

```text
# Unbounded point-patching & unsafe teardown
Pass-N (15 findings) -> patch -> Pass-N+1 (20 findings) -> patch -> Pass-N+2 (27 findings)...
Remove-Item -Recurse -Force <worktree-with-live-.venv-junction>
"Waiting 5 minutes for CI..." (ends turn after prior one-shot timer already fired)
```

### Correct

```text
# Bounded threat-model audit + circuit breaker + safe rolling teardown
define production input domain -> bounded cross-family audit
  -> if findings diverge across 2-3 passes: trigger circuit breaker (unify state machine or split follow-up refactor issue)
  -> arm fresh one-shot schedule timer on every CI/Merge-Queue wait turn
  -> after merge: unmount <worktree>/.venv reparse point -> verify main .venv -> remove worktree -> git worktree prune
```
