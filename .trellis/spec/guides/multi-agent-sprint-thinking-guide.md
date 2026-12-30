# Multi-Agent Sprint & Worktree Thinking Guide

Use this checklist before fanning out parallel Git worktrees, dispatching
subagents, running blind red-team passes, or tearing down worktrees. Binding
contracts live in
[Multi-Agent Sprint and Worktree Governance](../backend/multi-agent-worktree-governance.md),
[GitHub Merge Governance](../backend/github-merge-governance.md), and
[Trellis Direct-Session Prearchive Gate](../backend/trellis-prearchive-gate.md).

## Before fanning out worktrees

- Do target issues touch disjoint files/modules from each other and from open PRs?
- Is there enough free disk headroom for `N` concurrent Rust `target/` trees,
  and is rolling post-merge cleanup planned after **each** merged PR?
- Which tier owns each phase—high-reasoning models for triage/architecture/blind
  review, and high-throughput execution models (such as Helium) for gate cleanup,
  asset sealing, Trellis archive, PR/Merge Queue monitoring, and teardown?

## Before and during blind red-team audits

- Does the audit prompt state the **production input-domain boundary** (e.g.,
  append-only logs, crash tail truncation, 30-day archive rescan, SSE EOF) so
  out-of-domain synthetic tampering does not masquerade as a P1 release blocker?
- Compare finding counts across passes: did total `P0/P1/P2` strictly decrease?
- Have 2–3 consecutive passes plateaued or diverged (`N -> >= N`), or has a
  single `.rs` file grown past ~3,000 lines? If yes, **trigger the circuit
  breaker** instead of writing another round of cross-phase point patches.

## During local gates, CI, and Merge Queue handoff

- Use fast inner-loop checks (`cargo check` / `rust:clippy` / single test filter)
  while iterating; reserve full `CARGO_INCREMENTAL=0` + `CARGO_BUILD_JOBS=2`
  runs for the outer seal gate.
- Did you complete Trellis archive and post-archive `check:contracts` **before**
  enabling `gh pr merge --auto --match-head-commit <sha>`?
- Before ending **every** turn that waits on GitHub Actions or Merge Queue, did
  you call `schedule` to arm a fresh one-shot wakeup timer in that same turn?
- Are PR/Issue bodies and tracked Trellis files 100% free of concrete
  workstation paths?

## Before tearing down a worktree

- Does `<worktree>/.venv` exist as a junction or symlink? Unmount the reparse
  point **first** (`cmd /c rmdir "<worktree>\.venv"` on Windows) and verify the
  main checkout's `.venv` Python executable still exists before removing the
  worktree directory and running `git worktree prune`.

## Stop signs

- Running Pass-4+ point patches on a diverging static-audit report without
  unifying the underlying state machine or splitting a tracked refactor issue.
- Letting a single `.rs` file accumulate tens of thousands of lines of tangled
  phase maps and monolithic test fixtures.
- Ending a CI-wait turn after a one-shot timer has already fired without arming
  a new `schedule` timer (causes `idle` stall).
- Running recursive delete (`Remove-Item -Recurse` / `rm -rf`) on a worktree
  before unmounting a shared `.venv` junction.
