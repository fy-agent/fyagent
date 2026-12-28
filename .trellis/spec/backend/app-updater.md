# Application Updater Contract

## 1. Scope / Trigger

Read this contract before changing `src-tauri/src/updater/`, its eight Tauri
commands, startup scheduling, update preferences or installer handoff.
`mod.rs` owns the process-wide service, snapshot and writer lock. `types.rs`
owns the camelCase wire format. `check.rs`, `manifest.rs` and `mirror.rs`
select a release. `download.rs`, `verify.rs` and `install.rs` turn its
platform asset into a verified pending update. `cache/` and `cache.rs` own
all updater file access. `handoff.rs` and `handoff/` own the platform launch.
Renderer entry and focus behavior belong to [Window Shell](../frontend/window-shell.md).
NSIS admission and relaunch belong to [Windows Installer](./windows-installer.md).

## 2. Commands and events

| Tauri command | Input | Successful reply |
| --- | --- | --- |
| `get_app_update_state` | none | `AppUpdateStateSnapshot` |
| `check_app_update` | optional `options` with manual flag, source overrides and expected revision | snapshot |
| `skip_app_update_version` | optional expected `version` | snapshot with persisted skip |
| `download_app_update` | optional `options` with source overrides and expected revision | snapshot |
| `cancel_app_update_download` | none | available snapshot |
| `apply_app_update` | optional `options` with action and `confirmActiveJobs` | `ApplyAppUpdateResult` |
| `get_updater_cache_info` | none | `UpdaterCacheInfo` |
| `clear_updater_cache` | none | freshly measured `UpdaterCacheInfo` |

`app-updater-state` carries the complete snapshot. Native code emits under the
state lock. A check or download accepts the **current** `requestRevision` as a
precondition and advances it on admission. Changing source, skipping or
cancelling also advances it and invalidates older work. The writer lock lets the
old download release its file handles before the next download or cleanup.
Progress, source fallback and terminal results may share a revision.

`save_settings` validates and normalizes the HTTPS prefix, preserves the
native-owned skipped version and refreshes the service's preferences. An unset
custom prefix must be omitted from the saved settings object. Selecting custom
mode requires a prefix. For check/download overrides, omission uses the saved
value and explicit `null` clears the per-request override.

## 3. Contracts

### Startup and release selection

- Native startup claims `STARTUP_UPDATE_CHECKED` once after the usable renderer
  signals readiness (`frontend-deeplink-ready`). Native setup also checks the
  readiness flag in case the renderer committed before service registration.
  The atomic claim covers both paths. There is no recurring update timer.
- First boot at or beyond a pending target removes the old installer and handoff
  script, removes the pending marker last, and skips the network request. On
  other starts, expire partial files older than seven days. With startup checks
  enabled, reverify an eligible pending installer before fetching a manifest.
- The v3 manifest binds FyAgent, a strict SemVer and its matching tag to the
  official release URL, exact installer name, positive size and SHA-256.
  Match Windows x64 or arm64, or macOS universal. Require exactly one matching
  asset. Present release notes exclusively as plain text.
- Auto checks fetch the manifest from the official GitHub release first, then
  try `https://gh-proxy.com/`. Auto **downloads** try that mirror first, then
  GitHub. Official mode uses GitHub alone. Custom mode tries the configured
  prefix followed by GitHub. Requests reuse the installer proxy policy. A
  custom endpoint must pass HTTPS/public-host, DNS and redirect restrictions.
- `etag.json` binds the validated manifest, notes and response validators to
  the source URL. Use `If-None-Match` and/or `If-Modified-Since` for that
  source. A 304 requires a valid matching cached manifest with a validator.
  A silent 304 or skipped release suppresses the badge. A manual check can
  rediscover a newer cached or previously skipped version. Silent network
  failure logs the reason and returns to idle.

### Installer integrity and handoff

1. Stream to `downloads/<asset>.part`. Resume only after validating the range
   response. Cancellation retains resumable bytes. A failed candidate discards
   its part before trying the next channel. Local cache, part-open, size-drift,
   write or sync failures report the `cache` stage (`cache_failed`) and abort
   immediately without switching channels or removing existing partial bytes.
2. Verify exact `sizeBytes`, SHA-256 and platform signature before promotion.
   Windows uses Authenticode with the Certum publisher and certificate SHA-256
   from `docs/release/windows-offline-signing-policy.json`. macOS checks the
   pinned Developer ID leaf and TeamIdentifier, secure timestamp, codesign
   verification and stapled notarization ticket. Every source, including GitHub,
   passes the same checks. A failed check blocks launch and removes the bad
   file, surfacing any cleanup failure.
3. Atomically rename the verified part, then persist `pending-update.json`.
   On apply, reopen the recorded asset through the cache boundary and recheck
   size, hash, signature and file identity. Hold the verified file across the
   handoff to prevent time-of-check/time-of-use (TOCTOU) substitution.
4. Windows reports `confirmationRequired` for active local installer jobs.
   After explicit confirmation it requests eligible cancellations and waits
   for jobs to settle. The detached helper takes its own read-only installer
   handle and signals `READY`. The parent claims normal exit/cleanup and
   authorizes continuation. The helper waits for the parent and relevant
   `fyagent.exe` and `fyagent-user-helper.exe` processes to exit normally.
   Timeout aborts and logs. Force-killing either process is prohibited. The
   helper revalidates path, size, hash and pinned Authenticode identity before
   launching NSIS with `/P /UPDATE /R`.
5. macOS opens the verified disk image or reveals it in Finder through the
   native file reference. The user drags the application into Applications.

### Cache ownership

All updater I/O is rooted at `<app_cache_dir>/updater/`. Only the backend
selects file names and paths. macOS traverses directories with no-follow
descriptors. Windows pins ancestors and refuses junctions and other reparse
points. File reads/writes require a regular single-link file. Cleanup never
traverses symlink targets, user databases, `~/.fyagent` or third-party CLI
configuration. Manual cleanup clears downloads, validators and the pending
record, invalidates ready state, and remeasures the cache. A retained handoff
log or script can contribute to the measured total.

## 4. Validation & Error Matrix

| Condition | Result |
| --- | --- |
| Expected revision differs | Reject the request before modifying state. |
| No eligible asset or all sources fail | A manual operation reports stage and reason. |
| Local cache, part-open, size-drift, write or sync failure during download | Report `cache` stage (`cache_failed`) and abort without switching channels or removing existing partial bytes. |
| Failed size, hash, signature or prelaunch recheck | Block the action, invalidate the affected installer and report the failure. |
| Checking, downloading, verifying or handing off | Reject manual cache cleanup. |
| Missing, malformed or unverifiable pending record | Never install from a guessed path. |
| Windows jobs or processes exceed their exit deadline | Abort the handoff before starting NSIS. |

## 5. Good / Base / Bad Cases

- **Good:** A mirror times out midway through a Windows x64 download. The
  service removes those partial bytes, reports the official channel and
  verifies the complete official asset before marking it ready.
- **Base:** A returning user has a valid ETag and a skipped release. A silent
  304 leaves About quiet. An explicit check can offer that same newer release
  and its cached notes.
- **Bad:** The path recorded in a pending update now resolves to another
  file. Opening it based on the earlier download check would cross the trust
  boundary. Apply must revalidate the recorded identity and reject substitution.

## 6. Tests Required

The Rust suites under `updater/` cover startup admission, conditional checks,
source fallback, Range, revision invalidation, cache traversal, signature
rejection and replacement before handoff. The default capability must include
`allow-app-updater` with exactly the eight commands above, registered in
`lib.rs` and projected by `commands/updater.rs`. The structure asset contract,
native ACL tests and renderer AST scan must agree. Keep all eight literal IPC
calls in the deferred updater adapter and validate incoming replies and events
at that boundary. Run the updater domain/renderer tests and route-chunk gate.
Native upgrade evidence requires a signed release and an actual handoff on
the corresponding operating system.
