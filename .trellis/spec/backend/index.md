# Backend Development Guidelines

This directory contains the current Rust host, persistence, native-platform,
delivery, and repository-governance contracts. This index is a discovery
surface, not a second source of behavior. Exact signatures, state machines,
error matrices, tests, paths, and security rules belong in the linked owner.

## Reading order

1. Start with [Rust Host Modular Boundaries](./modular-boundaries.md) and
   [Backend Reuse](./reuse.md).
2. Read [Development Environment](./development-environment.md),
   [Repository Task Runner](./task-runner-contract.md), and
   [Database Persistence](./database-persistence.md) when changing shared
   runtime or repository infrastructure.
3. Read the focused feature contract that owns the data, filesystem, process,
   network, secret, or IPC behavior being changed. Managed Auth is split into
   [core/vault/migration](./managed-auth.md),
   [provider login sessions](./managed-auth-login.md),
   [consumer projection](./managed-auth-consumers.md), and
   [managed account proxy binding](./managed-account-proxy.md); cite only the
   owner of the behavior being changed.
4. For platform or delivery work, also read the matching Windows/macOS and
   CI/release governance contracts.

## Core architecture and repository infrastructure

Security-alert triage and independent scan evidence are owned by
[Security Review](./security-review.md), including dependency reachability,
secret handling, native source checks, and residual-risk reporting.

| Contract                                                                     | Owns                                                                                                                            |
| ---------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| [Rust Host Modular Boundaries](./modular-boundaries.md)                      | Module responsibilities, dependency direction, command/service/platform separation, and top-level composition.                  |
| [Rust File Size Budget](./rust-file-size.md)                                 | 1,000-line ceiling for new .rs files, downward ratchet for legacy monoliths, facade splitting pattern, and visibility rules.  |
| [Backend Reuse](./reuse.md)                                                  | Existing-owner, adopted-dependency, open-source, adapter, and bespoke implementation order.                                     |
| [Development Environment](./development-environment.md)                      | Toolchain authority, bootstrap, host support, locks, optional macOS Windows-MSVC diagnostics, and environment verification.     |
| [Optional Codex Development Hooks](./development-hooks.md)                   | Optional Codex hook files, timeout/failure behavior, and Trellis-version ownership.                                             |
| [Repository Task Runner](./task-runner-contract.md)                          | Public `mise run` API, effects, parameter transport, composition, mutation policy, generated docs, and canonical checks.        |
| [Native Host Task Execution](./native-task-runner.md)                        | Foreground process trees, Windows executable/MSVC child environment, and macOS signed development runner.                       |
| [Optional Windows-MSVC Cross Diagnostic](./windows-msvc-cross-diagnostic.md) | macOS advisory/strict preflight/default-no cross Clippy and its non-acceptance evidence boundary.                               |
| [Trellis Direct-Session Prearchive Gate](./trellis-prearchive-gate.md)       | Exact active-task/session proof and private one-task exclusion before archive.                                                  |
| [Supported-Platform Governance](./supported-platform-governance.md)          | Platform-sensitive source/raster identities, one-snapshot repository scans, and fail-closed review seals.                       |
| [Repository Root and Tool Configuration](./repository-layout.md)             | Root discovery exceptions, explicit config locations, cwd/alias invariants and placement verification.                          |
| [Multi-Agent Sprint and Worktree Governance](./multi-agent-worktree-governance.md) | Orthogonal worktree isolation, `.venv` junction-safe teardown, two-tier Rust checks, 3-pass red-team circuit breaker, and async CI timer rules. |
| [Database Persistence](./database-persistence.md)                            | SQLite path, schema version, startup lifecycle, migrations, import/backup/restore, DAO placement, and transactional boundaries. |
| [Retired Legacy Cloud Sync](./auto-sync.md)                                  | Retirement boundary, opaque legacy configuration preservation, and absence of cloud commands/workers.                           |
| [Application Identity](./application-identity.md)                            | Product names, identifiers, license/provenance identity, and migration boundaries.                                              |
| [Application Brand Assets](./application-brand-assets.md)                    | Canonical icons, asset derivation, platform packaging, and byte-level validation.                                               |
| [Application Version and Installer Assets](./fyagent-version-contract.md)    | Canonical version source, package versions, and installer filename contract.                                                    |
| [Main Window Layout](./main-window-layout.md)                                | Native geometry, maximize/work-area behavior, and renderer chrome boundary.                                                     |
| [Main Window Presentation](./window-presentation.md)                         | Hidden startup, content readiness, queued reveal, silent mode and failure recovery.                                             |

## Product, configuration, and runtime security

[Provider Credential Persistence](./provider-credentials.md) owns production Codex
SecretRef saves, migration, native consumers and secret-free Provider exports.

[Portable Configuration Pack](./config-pack.md) owns selected connection export,
strict import previews, credentialless draft transactions and native file pickers.

[Device-local First-use Guide](./first-use-guide.md) owns new-install eligibility,
settings persistence, narrow commands and protection against stale settings saves.

[Retired Agent Health](./health.md) records the removed dedicated collector and retained domain capabilities.

[Reversible User Configuration](./reversible-user-config.md) owns the default
backup/atomic-write/undo mechanism, internal recovery and disclosure
metadata. Read it before any user-file write; domain-specific locks and native
path protections remain with the focused contracts below.

[Claude Code CLI](./claude-code-cli.md) owns the CLI-only distribution contract
and reuse of Grok's npm mirrors and ordinary-user execution boundary.

| Contract                                                                  | Owns                                                                                                                             |
| ------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------- |
| [SecretRef Native Backend](./secretref-backend.md)                        | Secret storage, opaque references, DTO redaction, and native evidence.                                                           |
| [Managed Auth Core](./managed-auth.md)                                    | Account metadata, Credential Sessions, SecretRef vault admission, JSON migration, refresh ownership, and Proxy token resolution. |
| [Managed Auth Login](./managed-auth-login.md)                             | Backend login sessions, OpenAI browser/Device Code, xAI Device Code, cancellation, reopen, and grant admission.                  |
| [Managed Auth Consumers](./managed-auth-consumers.md)                     | Codex/Grok/OpenCode connection observation, native projection gates, readback, ownership transfer, and restart evidence.         |
| [Managed Account Proxy](./managed-account-proxy.md)                       | Explicit OpenAI/xAI account binding to local Agent Providers, target handoff, and `fyagent_proxy` overview projection.           |
| [Deep-Link Import Security](./deeplink-import-security.md)                | Untrusted deep-link parsing, confirmation, import capabilities, and side-effect limits.                                          |
| [Change Plan Typed Executor](./change-plan-executor.md)                   | Typed plans, idempotency, execution phases, compensation, and partial results.                                                   |
| [Codex Provider Configuration](./codex-provider-configuration.md)         | Codex provider/auth projection, writer serialization, backup, rollback, and readback.                                            |
| [Codex Request-Source Selection](./codex-source-selection.md)             | Shared selector edits, account-versus-source write boundaries, and targeted live TOML projection.                                |
| [One-click Executable Software Installer](./codex-desktop-installer.md)   | Codex desktop discovery/install/update, PackageBridge/helper, signing, and transaction safety.                                   |
| [Session Migration](./session-migration.md)                               | Final-only packages, semantic identity, native restore receipts and honest capability evidence.                                  |
| [Codex Session Usage Sync](./codex-session-usage.md)                      | Codex JSONL usage import, typed deferred reasons, retry/fingerprint separation, and bounded logging.                             |
| [Usage and Quota Dashboard](./usage-quota-dashboard.md) | Dashboard IPC, per-field availability, daily and session drilldown, independent quota reads and source freshness. |
| [WorkBuddy Configuration](./workbuddy-configuration.md)                   | Revisioned WorkBuddy model/config writes, overwrite capabilities, backup, and reread.                                            |
| [External Agent Catalog and Runtime](./external-agent-catalog-runtime.md) | Static Agent catalog, capability/evidence projection, runtime observation, trusted launch, and ACL.                              |
| [External Agent Lifecycle](./external-agent-lifecycle.md)                 | Readiness, inventory, opaque targets, install/update/launch jobs, deployment orchestration, and recovery.                        |
| [External Agent Product Sources](./external-agent-sources.md)             | Product release discovery, exact npm admission, redirect/artifact bounds, and closed desktop identity.                           |
| [External Agent Auth](./external-agent-auth.md)                           | Login/logout/provider observation, Auth sessions, desktop target binding, and handoff semantics.                                 |
| [QoderWork Hooks Configuration](./qoderwork-hooks.md)                     | QoderWork Hooks snapshot, revisioned writes, allowed hooks, backup, and reread.                                                  |
| [External Agent Model Integration](./external-agent-models.md)            | TRAE model preflight/observation and OpenCode model persistence.                                                                 |
| [Skill Management](./skill-management.md)                                 | Skill SSOT, discovery, install/update/uninstall, backups, imports, archive safety, and target assignment.                        |
| [MCP Management](./mcp-management.md)                                     | MCP CRUD, validation, import, assignment, database state, and vendor live-file projection.                                       |
| [Proxy Runtime and Control](./proxy-runtime.md)                           | Tauri commands, listener lifecycle, takeover, provider switching, crash recovery, and breaker administration.                    |
| [Local Proxy Request Pipeline](./local-proxy-pipeline.md)                 | Listener admission, request routing, permits, provider transforms, retry/streaming, and usage recording.                         |

## Native platforms and distribution

| Contract                                                              | Owns                                                                                                                     |
| --------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------ |
| [Windows Shell-user Runtime](./windows-runtime-security.md)           | Explorer-user authority, per-user paths/HKU, hidden Tauri paths, single-instance input, and interactive HTTP COM launch. |
| [Windows Agent Runtime Security](./windows-agent-runtime-security.md) | Trusted Agent EXE launch, closed Claude/Grok helper routes, LocalProcess parity, and inventory registry rights.          |
| [App Updater](./app-updater.md)                                       | Post-ready checks, download sources, release verification, installation handoff, updater cache and IPC.                  |
| [Windows Installer](./windows-installer.md)                           | NSIS mechanics, bounded cleanup, signing evidence, uninstall ownership, and native diagnostics.                          |
| [macOS Privileged System-Commit Helper](./macos-system-commit.md)     | Blessed helper, C ABI, product/slot integers, `MacSystemCommitPort`, and production enablement gates.                    |
| [macOS Styled DMG Layout](./macos-dmg-layout.md)                      | DMG contents, Finder metadata, retries, byte preservation, and layout verification.                                      |
| [GitHub CI Workflow](./github-ci-workflow.md)                         | PR/merge-group classification, domain jobs, required aggregation, runner/toolchain evidence, and failure semantics.      |
| [GitHub Branch-Push Commit Policy](./github-push-commit-policy.md)    | Lightweight push-range fallback, topology-aware commit subjects, and queue-ref exclusion.                                |
| [GitHub Release Workflow](./github-release-workflow.md)               | Release identity, native builds, signing/notarization, assets, attestation, draft recovery, and publication.             |
| [GitHub Merge Governance](./github-merge-governance.md)               | Merge Queue, merge method, task/spec lifecycle, and merge-readiness governance.                                          |
| [CC Switch Upstream Synchronization](./upstream-sync.md)              | Immutable upstream identity, ancestry-preserving merge, conflict precedence, and provenance handoff.                     |

## Compatibility entry points

- [External Agent P0](./external-agent-p0.md) routes archived broad Agent,
  Skill, and MCP references to focused owners.
- [External Agent Configuration](./external-agent-configuration.md) routes
  archived combined Qoder/TRAE/OpenCode configuration references.

New task context must cite the smallest focused contract above.

## Maintenance rules

- Keep stable current contracts here. Put investigation logs, migration dates,
  run IDs, reviewed commit hashes, and one-time evidence in Trellis tasks,
  provenance ledgers, CHANGELOG, or Git history.
- Do not copy tool versions from repository authority files into generic specs.
  Contracts may require equality with those sources without duplicating them.
- When two specs touch one operation, name one semantic owner and make the
  other describe only its boundary or orchestration role.
- High-risk native/security/release contracts may remain long when splitting
  would hide fail-closed ordering, rollback, or evidence requirements.

## Quality Check

Use every affected contract's **Tests Required** section. The standard local
implementation gate is `mise run check`; focused backend work may start with
`mise run check:backend`, while docs/task/version/release contract changes use
`mise run check:contracts`. Before archiving an active Trellis task, run the
matching prearchive gate with its exact `--exclude-active-task` path. Portable
checks never replace native runtime, installer, signing, notarization, or
publication evidence required by the owning contract.

Native tests that set or depend on process-wide fixture homes such as
`FYAGENT_TEST_HOME` must use the existing `#[serial_test::serial]` lock and an
RAII guard that restores the previous environment value. A separate temporary
config directory is insufficient when preview/apply also observes a preserved
file through the home resolver. Keep the production revision/target guard and
test assertions intact; do not mask fixture races with retries or weakened
admission. Test-local readers that use only explicit paths need no extra lock.
