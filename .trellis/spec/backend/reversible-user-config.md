# Reversible User Configuration Writes

## 1. Scope / Trigger

Read before adding or changing a write/delete of a user's configuration or
credential file, before bypassing the common file writer, or before changing
file-impact disclosure and recovery IPC. Mechanism owners are
`src-tauri/src/config.rs` and `config/recovery.rs`. Domain locks, parsers,
permissions and multi-resource compensation remain with the originating service.

## 2. Signatures

```text
config::atomic_write(path, bytes) -> Result<(), AppError>
config::atomic_write_private(path, bytes) -> Result<(), AppError>
config::delete_file(path) -> Result<(), AppError>
config::file_mutation_scope() -> synchronous, non-Send RAII guard
config::file_restore_scope(native_expected_files) -> synchronous, non-Send RAII guard
config::file_write_target(path) -> { path, backupPath, exists }
config::file_recovery(path) -> optional native recovery receipt
config::restore_file_recovery(path, receiptId) -> Result<(), AppError>
```

Internal proxy recovery and write-failure compensation retain the common writer
and per-file receipts. `allow-user-config-recovery` grants only the proxy
restoration preview.

Managed model writes and bulk Skill/MCP assignments publish a separate
operation-level history under the fixed device-local `~/.fyagent/change-snapshots`
directory. The 30 retained entries cover actual changes. A successful writer
can return its own `snapshotId` for immediate undo. Each batch is one entry.

`allow-change-snapshots` grants `list_change_snapshots({limit?})` and
`undo_change_snapshot({snapshotId,forceOverwriteExternal?,expectedConflictPaths?})` to the local main
window. Summaries expose display paths. The native service retains the original
bytes, credential references, guarded directory projections and assignment
flags. Undo checks all resources before applying, returns `conflictPaths` for
external drift, and verifies restoration before recording `undoneAt`.
On force, the caller can echo the displayed paths in `expectedConflictPaths`.
A newly conflicting path returns the full current list before any restoration.
For callers that omit the list, the running host remembers paths reported for
that snapshot. Overlapping legacy prompts can authorize only their common paths.
Successful undo refreshes the native tray menu.
Replaying a completed undo returns `already_undone`.

When an MCP batch is interrupted, its durable preimages and last checkpointed
file hashes remain available in history. A change after the last checkpoint
requires confirmation. Provider saves also retain a scoped baseline when the
post-write state cannot be read. An older interrupted stage without a usable
domain records a recovery notice and retains its preimages. On macOS, the
private ledger refuses extended ACLs on its directory, database and sidecars.

## 3. Contracts

### Backup is the default write boundary

- `atomic_write`, private writes, JSON/text writers and `delete_file` route
  through the same serialized recovery owner. A caller cannot opt out via IPC.
- A changed existing file receives one adjacent `<filename>.fyagent.backup`
  containing its exact preimage. A no-op does not rotate an earlier useful
  backup. A first creation has no fabricated empty backup; undo removes the
  new file. A deletion also retains its preimage.
- The adjacent `<filename>.fyagent.undo.json` contains only schema version,
  UUID, path binding and pre/postimage digests. It is a private local recovery
  record, not a credential payload or renderer API. Backup and receipt must be
  persisted before the primary mutation. Backup/permission/receipt failure
  authorizes no primary write.
- Same-directory exclusive temporary creation, flush/sync and native atomic
  replacement avoid half-written primary files. Unix private writes/backups
  are `0600` before publication. Windows uses `ReplaceFileW` for ordinary configuration files, never a
  delete-primary fallback. Refuse symlink/non-regular leaves and unreadable or
  oversized inputs. Recovery reads are bounded to 64 MiB and markers to 4 KiB.
- Recheck the source before committing. On a failed primary write, compensate
  only while the live bytes are still this operation's expected state; retain
  the backup and report uncertainty when ownership cannot be established.
  This is a per-file atomicity/compensation contract, not filesystem-wide ACID,
  universal cross-process locking, or a guarantee against every external race.

### One user operation may perform multiple internal writes

Provider mutation/result, source switch and Quick Setup entrypoints create a
`file_mutation_scope`. A nested synchronous scope shares the outer operation.
For repeated writes to one path, the first preimage is retained and the receipt
tracks the final postimage. This prevents a later MCP reconciliation from
replacing the useful backup with an intermediate model configuration. A
receipt/source mismatch aborts rather than treating an external write as an
internal continuation. The guard is non-Send and must not cross an await or
thread handoff. This grouping does not make several files or database rows one
atomic transaction.

Proxy exit can constrain existing format writers with `file_restore_scope`.
The native proxy owner first admits the backup and path-bound receipts. Each
ordinary write then compares the current file to that expected postimage while
holding the existing writer lock, before rotating any backup or writing bytes.
Unlisted paths are rejected, including native login files outside proxy
ownership. Successful internal writes advance only that scope's expected hash;
an external edit between files stops the next write and preserves completed
files. The scope does not hold the writer lock while invoking format writers,
does not nest, never crosses an await, and changes no ordinary writer behavior
after drop. This is per-file conflict protection, not cross-file atomicity.

### Claude Quick Setup preview and independent file results

`services/provider/claude_write_projection.rs` owns the private Claude preview
and apply contract. Preview is read-only and retains complete inputs, paths,
preimages and expected bytes in a process-private bounded store. Apply accepts
only a canonical preview UUID, claims it once, and checks retained inputs under
the existing Claude switch lock before business writes. Changed or expired
inputs return stale with zero business writes. The legacy request-bearing
Claude command rejects before calling the writer.

Settings and MCP root projection share their existing production builders.
An empty MCP collection preserves the old no-projection behavior; a nonempty
all-disabled collection still removes managed IDs. Unknown root fields and
unmanaged server Values are preserved. Proxy takeover retains its MCP skip.

Each file retains its own attempted/failed fact and owned recovery result.
Never infer the file stage from the Provider transaction's global error.
Attempted failure with confirmed retained/restored preimage is `rolledBack`;
only a writer that was never called is `notAttempted`. Unsettled readback is
`unknown`. Provider success with one failed file remains partial. Compensation
checks each file independently, refuses external edits and continues checking
the other file; file recovery leaves the saved Provider row intact.

### Explicit exceptions are not alternate normal writers

`atomic_write_unbacked` is private. Crate-scoped `write_backup_file` writes a
backup/export artifact without recursively backing up the backup;
`restore_file_preimage` is for domain compensation without rotating recovery
history to failed intermediate bytes. Architecture tests enumerate their
owners. A new bypass caller requires review and a corresponding negative
boundary test; ordinary config writes never use these helpers.

The local encrypted vault owns its recovery journal and holds its directory
lease while publishing. Only its storage layer may call `write_vault_file`.
Validate the private staged file and destination under the desktop identity,
then recheck parent, file identities and digests. Keep exclusive publication
when the destination was absent. For an existing Windows vault file, rename
the verified sibling into place. On Windows Server 2025, `ReplaceFileW` can
merge an additional access entry, breaking the single-user permission check.
Never accept that extra entry. Recheck the published identity, permissions
and exact bytes. Do not create adjacent configuration undo artifacts.

WorkBuddy and Qoder protected native writers retain their existing focused
transaction/backup contracts. This mechanism is not permission to replace
their handle/ACL/path protections with a weaker generic writer.

### Disclosure and recovery

- Before a user-confirmed mutation, expose the actual write/create paths,
  backup paths, unchanged paths where relevant, and how recovery works.
  Native-owned display metadata is the narrow path-disclosure exception:
  paths under the frozen home use `~`; overrides outside it remain truthful.
  No tokens, contents, secret locators or digests cross the boundary.
- Recovery validates receipt/path/current postimage and backup preimage, then
  restores exact bytes or removes a newly-created file. It survives process
  restart. Stale receipts, changed primaries or changed backups fail closed.
  Domain-owned locks remain with internal recovery callers.
- Historical backups without receipts remain available for manual recovery;
  no user file-recovery command authorizes automatic file restoration.
- File recovery does not remove saved accounts/Provider rows or revoke server
  grants. Internal compensation rereads affected domain state. Manual recovery
  may require reopening the external software. A successful disk write is
  not proof of external software pickup.

## 4. Validation & Error Matrix

| Condition                                                        | Required result                                                      |
| ---------------------------------------------------------------- | -------------------------------------------------------------------- |
| Backup or marker cannot be written                               | Primary remains unchanged; no success                                |
| Source bytes already equal desired bytes                         | No backup/receipt rotation                                           |
| First creation                                                   | No fake original backup; receipt authorizes guarded deletion on undo |
| Later internal rewrite in one scope                              | Preserve the operation's first preimage                              |
| User/external write after the operation                          | `conflict`; do not overwrite it                                      |
| Receipt expired by a newer write, malformed or from another path | Reject                                                               |
| Backup changed, symlinked or unreadable                          | No automatic restore                                                 |
| Domain compensation cannot confirm ownership                     | Keep recovery evidence and surface uncertainty                       |
| User provides arbitrary path through IPC                         | Reject before filesystem access                                      |
| Restoring a file succeeds but metadata/readback fails            | Do not claim the entire application transaction rolled back          |

## 5. Good / Base / Bad Cases

Good: source switch plus MCP synchronization leaves one exact pre-operation
config backup. Base: first creation can be undone by guarded deletion. Bad:
backing up after truncation, ignoring backup failure, unconditionally restoring
over newer external bytes, or presenting OAuth logout as reversible file undo.

## 6. Tests Required

Run `mise run rust:test`, `mise run rust:clippy`, `mise run test:unit --
tests/architecture/rustModuleBoundaries.test.ts`, `mise run typecheck` and
`mise run test:unit`. Core tests cover exact bytes, backup failure, no-op history,
creation/deletion, stale receipts, corruption, symlink/permissions, failed-write
compensation and scoped rewrites. Parser/UI tests cover file-impact metadata
without credentials, cancel-before-write, one-shot confirmation and independent
Claude file results. Native Windows evidence remains separate from portable tests.

## 7. Wrong vs Correct

```text
wrong: fs::write(user_config, replacement); backup_later()
wrong: reset live file from any existing *.backup without revision checks
correct: validate -> exact preimage backup + receipt -> atomic replacement
         -> readback -> guarded restore using the matching receipt
```

### Editing or disabling an enabled Prompt

The library list returns saved rows. Workspace pack and SSH previews read the
live file through the recovery reader and overlay nonblank text in memory.
With no enabled row, include the live text alongside any disabled templates.
These reads preserve the saved content and timestamps used for conflict checks.

Compare the live file bytes with the previous enabled library row before
writing. If the external bytes can contain rotating authorization, preserve
the file and refuse the conflicting edit without copying its contents into the
library or an undo image. For ordinary differing UTF-8 content, save a
timestamped, disabled backup row with its own UUID. Editing returns a conflict and keeps the enabled row
and live file intact. Disabling the last prompt commits the disabled flag and
leaves the externally edited file in place. When the baseline matches, the
usual write, clear and database-failure compensation rules apply.

### Recovering interrupted MCP and Prompt writes

The five MCP and Prompt create/update, delete and enable actions reserve an
operation before writing. The preview binds the business database identity,
incarnation, exact state and previous configuration revision. A matching
operation ID with matching input only queries its receipt. Reusing an ID
with other input must fail.

- A private capture in state 0 for these actions precedes every mutation.
  On abandoned-writer recovery discard that capture. Never promote it to a
  file-only undo. Other legacy writers retain their own recovery rules.
- Before mutation, commit the staged history, per-object head and encrypted
  review evidence together. Store digests of database identity, item IDs,
  generation, rows, paths and bytes, plus native target selectors. Check the
  sealed evidence can be opened before authorizing a write. Publication and
  the original receipt then commit together. A protected image has no undo ID.
  After a write error, only exact database and file readback proves rollback.
- Pending heads block new previews, compatibility writes and undo. Keep
  interrupted entries visible beyond the usual 30 entries. A missing review
  index does not prove completion. Reconstruct only from a readable, bound
  preimage. Preserve the block if the evidence is insufficient. Older MCP
  flag and preference undo must also check this reservation and may proceed
  only for independent services.
- Include disabled backups of the captured external prompt text in the review.
  When OpenCode changes its preferred file, resolve both allowed names from
  native policy. Bind both sets of current bytes or leave the entry blocked.
- Preview returns change indicators and an opaque process-bound review ID.
  Recheck current rows and bytes under the writer locks on explicit keep.
  That decision releases only this reservation and leaves the original outcome
  unknown. It cannot rewrite the user's configuration or authorize an undo.
  Keep sealed ownership evidence for overlap checks until the entry expires.
  On a lost reply read back the history, never resend a write or infer success
  from absence. Cancellation has no effect on the underlying reservation.

### Prompt public import source-read boundary

`PromptService::import_from_file` reads the natively resolved source directly
with `read_to_string`; an `exists()` precheck must not collapse metadata failure
into a missing-file result. Preserve the read error kind before library mutation.
The current explicit import constructs a fresh UUID disabled row and follows the
library-only DAO path, so it does not invoke the live writer or produce new
backup/undo files. Source-read failure precedes this row; DAO failure is a
separate stage and the public error remains unconfirmed. This narrow contract
is not a promise that arbitrary I/O implies no writes, nor that enabled Prompt
upsert, compensation or other domain writers share the same behavior.

Existing Prompt tests retain library/source/recovery preimages on missing,
directory and invalid-UTF-8 source reads, and on a connection-local injected DAO
refusal. Windows fixtures initialize the real frozen user context before the
temporary HOME override; restore the prior environment and in-memory settings
without persisting real configuration. These test definitions require actual
main-thread execution evidence before reporting PASS.
