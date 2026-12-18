# MCP Management Contract

## 1. Scope / Trigger

Read this contract before changing MCP server CRUD, server-spec validation,
application assignment, import, SQLite persistence, vendor live-file
projection, or the QoderWork/TRAE external MCP preflight surface.

Primary owners are:

- `src-tauri/src/commands/mcp.rs` for unified and compatibility Tauri commands;
- `src-tauri/src/services/mcp.rs` for CRUD, assignment ordering, locking,
  import, and multi-target synchronization;
- `src-tauri/src/mcp/**` for target-specific parse/write/remove adapters and
  shared server-spec validation; private `mcp/json_document.rs` owns the common
  QoderWork/TRAE Work/WorkBuddy JSON document read/backup/write mechanics;
- `src-tauri/src/database/dao/mcp.rs` for the durable row and nine assignment
  flags;
- `src-tauri/src/commands/traework.rs` and
  `src-tauri/src/services/traework.rs` for non-executing Qoder/TRAE external MCP
  validation.

Renderer behavior is owned by [MCP](../frontend/mcp.md) and
[Shared Assignment](../frontend/assignments.md). SQLite lifecycle is
owned by [Database Persistence](./database-persistence.md).

## 2. Signatures

The native `McpTargetId` domain is closed and contains nine IDs:

```text
claude | codex | gemini | grokbuild | opencode | hermes |
qoderwork | trae-work | workbuddy
```

The renderer presentation subset is the seven catalog-aligned targets documented by
[Shared Assignment](../frontend/assignments.md). QoderWork, TRAE Work,
and WorkBuddy are direct target IDs rather than `AppType` conversions.

The current unified Tauri commands are:

```text
get_mcp_servers() -> IndexMap<String, McpServerView>
upsert_mcp_server(server: McpServer) -> ()
delete_mcp_server(id) -> bool
toggle_mcp_app(server_id, app, enabled) -> ()
import_mcp_from_apps(sources?: Vec<McpTargetId>) -> McpImportReport
```

The shared native DTO is:

```text
McpServer {
  id, name,
  server: serde_json::Value,
  apps: McpApps,
  description?, homepage?, docs?, tags[]
}
McpServerView { flattened McpServer, sources: Vec<McpTargetId> }
McpImportReport {
  contractVersion: 1, sources: Vec<McpImportSourceResult>,
  projectionFailed: usize, projectionFailures: Vec<McpProjectionFailure>
}
McpProjectionFailure {
  target: McpTargetId, serverId: null | String,
  reason: "invalid_config" | "io_failed" | "projection_failed"
}
McpImportSourceResult {
  source: McpTargetId,
  added, assignmentChanged, unchanged, disabledSkipped: usize,
  failureCode: null | "source_failed"
}
```

Omitted `sources` retains the existing all-nine-source operation; an explicit
empty, duplicate or invalid selection is rejected before mutation. The report
preserves requested-source order. A failed source reports zero accepted counts
and a closed code; paths, executable values and secrets never enter it. The
management command response is now a report, rather than an inserted-row count;
internal compatibility import helpers may still return that count.

`McpServer` remains the write DTO. The read view adds independently observed
origins, stored as a closed enum array under settings key
`mcp_import_sources_v1:<serverId>`. Save provenance in the same source import
transaction, remove it with the durable row, and preserve it on ordinary edits.
There is no schema upgrade. Missing provenance stays unrecorded; malformed or
unsupported stored provenance must not be silently overwritten or invented
from an assignment flag or a catalogue ID.

The target-adapter validator in `src-tauri/src/mcp/validation.rs` accepts these
connection shapes when a live source is parsed or an enabled target is
projected:

```text
type omitted or "stdio" -> non-empty command
type "http"             -> non-empty url
type "sse"              -> non-empty url
```

External Qoder/TRAE preflight is a separate command and is not the CRUD write:

```text
validate_external_mcp_config(
  agent_id: qoderwork | trae-work,
  config: JSON value,
) -> TraeMcpValidationResult
```

`get_claude_mcp_status`, `read_claude_mcp_config`,
`upsert_claude_mcp_server`, `delete_claude_mcp_server`,
`validate_mcp_command`, `get_mcp_config`,
`upsert_mcp_server_in_config`, `delete_mcp_server_in_config`, and
`set_mcp_enabled` are compatibility surfaces. Renderer work uses `McpPort` and
the unified commands.

## 3. Contracts

### Validation and canonical data

- `McpApps` accepts a map of native target IDs to booleans. Missing flags
  default to false. The compatibility keys `claude-desktop` (including
  `claudeDesktop` and `claude_desktop`) and `openclaw` may only be false.
  Reject unknown targets, duplicate native keys and scoped values at decode
  time, before a full replacement can remove existing assignments. Keep the
  executable `server` object independent of these rules. During legacy JSON
  migration, a nonempty `environments` map or list blocks publication and
  archival for every client. The same rule applies to nonempty `servers` for
  unknown clients. Check assignment keys in the original JSON, including
  client names, server IDs, legacy `enabled` and unified `apps`, before
  accepting a last-value-wins representation. Require named objects for
  `mcp`, supported client records and unified server records. Positional
  arrays can bypass key validation. Empty sections, count metadata
  and the unified `mcp.servers` map remain valid. Aliases accepted by
  `AppType::from_str` do not enable new assignment keys.
- The unified Tauri DTO deserializes `McpServer.server` as
  `serde_json::Value`. `McpService::upsert_server` runs the shared
  `validate_server_spec` before taking the write lock, removing assignments,
  or writing SQLite, including when every target is disabled.
- Live-source parsers and target adapters apply `validate_server_spec` before
  accepting or serializing their target representation. A non-object value,
  unknown connection type, missing stdio `command`, or missing HTTP/SSE `url`
  is rejected before an upsert mutation and independently at live adapter
  boundaries. Independent import and resync operations can report projection
  failure after a valid row was saved.
- A valid new native entry with every target disabled saves only the
  library row. It does not create target directories, start commands, or
  contact a server. Existing stored rows are not silently rewritten by this
  validation boundary.
- A missing `type` is normalized semantically as stdio for validation and
  equivalence; it is not permission to discard unknown executable fields.
- Import equivalence removes only representation differences reviewed by
  `server_specs_are_equivalent` (`type=stdio`, empty args/env/headers/cwd, and
  matching `headers`/`http_headers`). Commands, arguments, environment, URLs,
  headers, and unknown fields otherwise remain exact.
- Hermes and OpenCode previously inferred SSE for unmarked remote entries.
  On reimport, an existing SSE row can match an implicitly inferred HTTP
  entry with the same executable fields. Explicit protocol choices remain
  strict. Reimport preserves the original Hermes transport omission.
- Source-side enablement is active unless the imported entry contains the
  explicit boolean `enabled: false`.
- SQLite is the durable FyAgent catalogue and stores all nine assignment flags.
  Vendor files remain independent execution surfaces and are never assumed to
  be transactionally coupled to SQLite.

### CRUD and assignment ordering

- Definition edits use the native config writer. Bind each plan to the
  complete selected row, import provenance, target preferences, affected
  files and prior definition revision. Apply the SQLite changes under a
  compare-and-swap after projection. Keep target locks through compensation.
- Even preference-only assignment tickets bind each distinct requested
  server's revision. A retained interruption invalidates earlier tickets when
  content happens to match. An operation already reserved still uses its own
  durable receipt. Mark possible mutation durably before the first write.
- Import and each later projection acquire the assignment lease separately.
  Read the catalogue under the projection locks. Refuse an affected source
  import and a blocked Claude collection. Per-entry adapters skip blocked
  entries, report them and can still project independent siblings.
  See [recovery](reversible-user-config.md#recovering-interrupted-mcp-and-prompt-writes).
- Before an operation mutates a live file, capture each affected file's
  actual contents or absence. Reject symlink traversal. On live mutation or
  SQLite write failure, restore changed files in reverse mutation order using
  their exact preimages. This preserves hand-written entries even on a first
  assignment. Compare each file against the operation's expected postimage
  before restoration. Preserve external edits, continue restoring other files,
  and report affected targets if rollback is incomplete.
- `delete_server` removes the server from every previously enabled live target
  before deleting the durable row. If any owned live removal fails, keep the
  row so the operation remains discoverable and retryable.
- Callers reread `get_mcp_servers` after mutation. A reread confirms FyAgent's
  durable assignment state only; the successful command result is also needed
  to claim that the requested live projection completed.

### Target adapters, import, and locks

- Target-specific syntax belongs only under `src-tauri/src/mcp/**`. Generic
  services pass the stored semantic server; each target adapter validates the
  shape it is about to parse/write. Pages and shared components do not
  serialize Claude JSON, Codex TOML, or vendor-specific files.
- Codex MCP and provider settings share `config.toml`; all read-modify-write
  paths use the same proxy/provider switch lock and preserve unrelated valid
  fields. Codex import preserves empty tool lists and nested per-tool approval
  settings in SQLite. Projection writes these through the Codex field allowlist.
- QoderWork, TRAE Work, and WorkBuddy adapters resolve their native roots,
  preserve unrelated entries, create the adapter-owned backup where specified,
  and skip creating a brand-new vendor file when the product/root is absent.
  They delegate `mcpServers` JSON mechanics to private `json_document` rather
  than copying parsers or writers. WorkBuddy's hidden-file import fallback and
  QoderWork's `streamable-http` import normalization remain adapter policy.
- `json_document::read_servers(path)` preserves existing missing/non-object-map
  read behavior. `write_servers(path, backup, root_error, servers)` validates the
  root and every server object before backup or mutation, preserves unrelated
  root and executable fields. Metadata sanitization applies only to the owned
  specification at the adapter call site, never to every sibling in the map:
  `enabled`, `source`, `id`, `name`, `description`, `tags`, `homepage`, `docs`.
  Nested fields with the same names are not metadata and must survive. An
  untouched sibling's enablement/source/unknown keys retain their exact values.
- The common writer uses the existing config reader, `serde_json` pretty
  serialization, exact-byte backup, and `config::atomic_write`. Preserve JSON
  key ordering; do not replace it with the generic recursively sorted writer.
  Invalid JSON/root/server or backup failure must not overwrite the original.
  This document owner adds no cross-file transaction or symlink guarantee and
  does not change the unified upsert validation boundary described above.
- Import parses each supported live source independently and commits a batch
  atomically per target. The same server ID with materially different
  executable specs is not silently merged across sources.
- Explicit source `enabled: false` is independent from executable equivalence.
  For an equivalent existing row it changes only that source's target flag;
  a new disabled row is skipped and counted. Missing enablement retains each
  source format's existing default. Conflict checks cover both enabled and
  disabled entries, stripping only validated control metadata while preserving
  executable command/args/env/URL/headers and unknown execution fields.
- Import first observes every selected live source and settles its independent
  database transaction. Then, under each target writer lock, it projects the
  complete managed collection only to selected targets whose source transaction
  succeeded. Failed sources and unselected target files are not projected.
- Projection is best-effort per server for non-Claude targets; every failed
  server write/removal adds a target/serverId/closed-reason entry. Claude retains
  its atomic collection projection and reports a single target failure with
  serverId=null. A target-level catalogue-read failure also uses serverId=null.
- projectionFailed equals projectionFailures.length, independent from source
  success counts. Projection failures never erase committed counts or stop
  later servers/targets. Raw native diagnostics remain outside the report;
  neither successful import nor projection proves a runtime connection.
- `sync_all_enabled` is best-effort across independent target files and reports
  aggregated failures after attempting the remaining targets.

### External MCP preflight and sensitive fields

- `validate_external_mcp_config` is restricted to QoderWork and TRAE Work. It
  parses a bounded config, validates supported transport fields and resolves a
  stdio executable without running it.
- The validation result is a closed DTO of findings/reason codes. It must not
  return raw environment values, secret headers, full command output, or a
  caller-controlled path.
- Validation is advisory and non-mutating. A successful preflight does not
  write the unified MCP row or either vendor file.
- MCP `env` and header values may be sensitive. The unified management DTO
  currently returns their raw values because the existing-server editor needs
  to round-trip them; this boundary is not SecretRef-backed or write-only.
  Ordinary list/detail/search, errors, logs, analytics, copy/export, and the
  external preflight DTO must redact or omit those values. The exact editor
  exception and renderer lifetime are owned by
  [MCP](../frontend/mcp.md).

## 4. Validation & Error Matrix

| Condition                                                                                               | Required result                                                                                                                      |
| ------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------ |
| Unified upsert sees a non-object server, unknown type, missing stdio command, or missing HTTP/SSE URL   | Reject before assignment removal or SQLite mutation. Live-source and projection adapters independently retain validation.            |
| New library entry has no enabled target                                                                 | Validate before saving only the library row; do not create target directories or claim runtime connection.                           |
| Unknown target ID                                                                                       | Reject before lock or mutation.                                                                                                      |
| Upsert or toggle fails to project or remove a live entry                                                | Keep the previous catalogue state and restore completed live changes in reverse order.                                               |
| Final save or assignment flag update fails                                                              | Restore changed live files to their original bytes or absence.                                                                       |
| A live file changes externally before rollback                                                          | Preserve the external change, report incomplete rollback for the target, and continue restoring the others.                          |
| Delete cannot remove one owned live entry                                                               | Keep the database row and return error for retry.                                                                                    |
| Imported ID has a materially different executable spec                                                  | Keep source conflict explicit; do not merge by ID alone.                                                                             |
| Equivalent existing source changes only enabled                                                         | Change only that target flag; preserve metadata and other eight target flags.                                                        |
| New imported source is explicitly disabled                                                              | Skip without a new row and report disabledSkipped.                                                                                   |
| Source transaction conflicts or fails                                                                   | Roll back that source, report source_failed and zero accepted counts; continue independent selected sources.                         |
| Stored provenance is missing/malformed/unsupported                                                      | Keep missing as unrecorded; never invent origin or overwrite unsupported data silently.                                              |
| Shared JSON projection has an invalid root/server or cannot create the backup                           | Return error without overwriting the original file; validation failures also preserve the previous backup.                           |
| One target sync fails during full reconciliation                                                        | Attempt independent targets, aggregate failures, and avoid global success.                                                           |
| External validation receives an unsupported Agent                                                       | Reject; only qoderwork/trae-work are valid.                                                                                          |
| Secret env/header value reaches ordinary UI, errors, logs, analytics, copy, export, or preflight result | Security regression. Raw values are permitted only in the explicit existing-server editor/query boundary documented by Renderer MCP. |

## 5. Good / Base / Bad Cases

- **Good:** disable a Codex server by removing its live TOML entry under the
  shared writer lock, then update the row and reread the catalogue.
- **Good:** import the same semantically equivalent stdio server from two
  targets after representation-only normalization, preserving both flags.
- **Base:** WorkBuddy is absent and has no MCP file; its adapter skips creating
  a vendor tree while other target projections continue.
- **Base:** external TRAE validation resolves a command and returns findings
  without writing SQLite or the vendor file.
- **Base:** an upsert removes an old assignment and the next target rejects its
  projection. Restore the old target's actual file and keep its stored flag.
- **Bad:** recreate a user's hand-written entry from catalogue data, clear an
  assignment flag before the remaining projections finish, overwrite an
  externally edited file during rollback, or expose credentials outside the
  editor.

## 6. Tests Required

Run the focused backend/renderer gates named by the repository task runner. Required
assertion owners include:

- `src-tauri/src/app_config/assignment_tests.rs`: an unsupported workspace-pack
  assignment leaves both the same-ID row and its live file intact. Unsupported
  scopes and repeated legacy assignments leave the original JSON available
  for retry. Unrelated snippets and opaque server parameters retain their
  previous parsing behavior.
- `src-tauri/src/mcp/validation.rs` and adapter tests: closed type set, required
  command/URL, representation-only equivalence, explicit-false source
  enablement, and validation before each live target parse/write;
- `src-tauri/src/services/mcp.rs`: upsert/toggle/delete ordering, target locks,
  invalid all-disabled upsert zero-write rejection and valid library-only
  saves, per-target atomic import, conflict handling, and aggregate
  synchronization failures, import projection failure counts/list serialization,
  successful-server/target continuation and unchanged failed-source files;
- `src-tauri/src/services/mcp_rollback_tests.rs`: later target failure preserves
  a same-ID hand-written entry and restores a removed assignment. Reject final
  SQLite saves and flag updates after observing the projected files, then
  verify exact byte restoration, original absence and unchanged catalogue data.
  An external edit survives rollback while other targets are restored;
- `src-tauri/src/mcp/**`: each adapter preserves unrelated entries, maps the
  supported transport correctly, removes only the owned ID, and keeps backup/
  absent-product behavior explicit;
- `src-tauri/src/mcp/json_document.rs`: exact original backup bytes, unknown and
  nested executable fields, all eight metadata keys, missing reads, invalid
  root/entry preservation, and backup failure before write. Architecture tests
  keep document mechanics private and prevent adapter-local copies;
- `src-tauri/src/database/dao/mcp.rs`: all nine flags round-trip, missing-row
  updates do not insert, and failed batch import rolls back that target batch;
  new/existing rows with false/true/missing enablement, strict spec conflicts for
  either flag, independent provenance reopen/delete, and unchanged other flags;
- JSON adapter tests: a sibling with explicit false and unknown/source metadata
  survives sync and removal of another owned entry unchanged;
- `src-tauri/src/services/traework.rs` and renderer platform tests: external MCP
  Agent/transport/reason enums are closed, executable resolution is
  non-executing, DTOs are redacted, and invoke payloads use `agentId/config`;
- `tests/renderer/features/authoritativeAssignment.test.tsx` and MCP page/Port tests:
  one serialized mutation, reread authority, exact seven-target order, and no
  direct Tauri/vendor serialization in the page.

Portable tests prove parsing and projected files in fixtures; they do not prove
that a real vendor process reloaded a changed MCP server.

## 7. Wrong vs Correct

Wrong:

```rust
state.db.update_mcp_server_target_enabled(id, &target, false)?;
remove_server_from_target(id, &target)?;
// A failed removal now leaves a false database flag while the Agent still runs it.
```

Correct:

```rust
McpService::toggle_target(&state, id, target, false)?;
// The service removes the live entry before committing the disabled flag.
```

Wrong:

```ts
await invoke("toggle_mcp_app", { serverId, app, enabled }); // feature page
setAssigned(enabled);
```

Correct:

```ts
await ports.mcp.toggleApp(serverId, app, enabled);
await mcpServersQuery.refetch();
// Treat an error as unconfirmed even if the reread durable flag changed.
```

## Library-only creation

Unified McpService::upsert_server reuses mcp::validate_server_spec before any
assignment removal or SQLite mutation, including all-disabled entries. Such
entries save to the library without creating target configuration directories,
starting commands, or contacting servers. Editing an existing row to disable
its last target still removes that live entry before saving. Renderer defaults no longer authorize
seven-target fan-out; explicit selected targets remain ordinary user mutations.
