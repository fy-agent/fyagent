# feat(remote-push): confirm first-time SSH host SHA-256 fingerprint (#442 Sub-item B)

## Context

Issue #442 Sub-item A (`tests/hdiutilRetry.test.ts` timeouts) already landed in PR #524 (`0e0d8b89c`).
This task implements **Sub-item B**: replacing blind TOFU (`StrictHostKeyChecking=accept-new`) on first-time unknown SSH targets in `src-tauri/src/services/remote_push/transport.rs` with an explicit SHA-256 host key fingerprint precheck and user confirmation step in `WorkspaceTransferDialog`.

Note: Sub-item C (splitting `.github/workflows/release.yml`) is handled in a sibling orthogonal PR.

## Requirements

1. During SSH target precheck (`test_ssh_target` / transport layer):
   - Check whether the target host (respecting custom port formatting `[host]:port` and `known_hosts` path) is already present via `ssh-keygen -F <lookup-host>`.
   - If already known: keep seamless existing behavior (no extra confirmation step).
   - If unknown (first-time connection): run bounded read-only `ssh-keyscan` (with explicit timeout, `-p <port>`, safe argv with no shell, `-` prefix host guard, no secret leakage), parse key fingerprint(s) via `ssh-keygen -lf -` (SHA-256 format), and return structured host-key trust status (`known` | `unknown_first_time` | `probe_failed`) plus the SHA-256 fingerprint summary to the frontend.
   - Do **not** blindly persist unknown host keys during precheck.
2. During `apply_ssh_config_push`:
   - Enforce explicit user confirmation / pinned expected fingerprint when the target host is unknown before allowing key acceptance and push (reject if unconfirmed or if fingerprint changed/mismatched; never weaken `StrictHostKeyChecking` to `no`).
   - Preserve all existing security properties (`Zeroizing`, stdin password passing, `--` terminator, `-` prefix guard, symlink guard).
3. Update `src/pages/models/WorkspaceTransferDialog.tsx` (and matching `src/shared/platform/**` ports/types, keeping `UserFacingError` rules and Simplified Chinese task-oriented copy) to display the first-time SHA-256 fingerprint clearly and require explicit checkbox confirmation before enabling push for an unknown host. Known hosts continue smoothly with no extra prompt.
4. Add unit tests covering: known host, first-time unknown host (fingerprint extraction + confirmation required + mismatch rejected), and probe failure. Preserve existing loopback/transport tests.

## Acceptance Criteria

- [ ] Precheck distinguishes `known`, `unknown_first_time` (with SHA-256 fingerprint), and `probe_failed` without mutating `known_hosts`.
- [ ] `apply_ssh_config_push` refuses unknown hosts without explicit confirmation + matching fingerprint, and keeps known hosts seamless.
- [ ] `WorkspaceTransferDialog` renders clear Simplified Chinese fingerprint confirmation for first-time hosts only, with zero internal jargon.
- [ ] Frontend checks (`typecheck`, `lint`, `format:check`, targeted/full unit tests) and Rust checks (`rust:fmt:check`, `rust:clippy`, `remote_push` `rust:test`) pass.
- [ ] Zero concrete workstation paths anywhere in modified or task files.
