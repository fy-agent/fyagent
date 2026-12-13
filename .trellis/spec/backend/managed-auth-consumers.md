# Managed Auth Consumer Projection Contract

## 1. Scope / Trigger

Applies to managed account connections for Codex, Grok Build, and OpenCode Desktop, connection observation, native auth-file projection, refresh-owner transfer, pending-restart behavior, and `managed_auth_apply_connection_action`.

Primary owners.

- `src-tauri/src/services/managed_auth/consumers/codex/mod.rs`
- `src-tauri/src/services/managed_auth/consumers/codex/{auth_document,delta,observation,project,swap}.rs`
- `src-tauri/src/services/managed_auth/{codex_handoff,codex_handoff_target,codex_drift}.rs`
- `src-tauri/src/services/managed_auth/{opencode_handoff,removal}.rs`
- `src-tauri/src/services/auth_fence.rs` and `src-tauri/src/database/dao/managed_auth.rs`
- `src-tauri/src/services/managed_auth/consumers/grok.rs`
- `src-tauri/src/services/managed_auth/consumers/opencode.rs`
- `src-tauri/src/services/managed_auth/consumers/opencode/{ownership,sqlite,storage}.rs`
- consumer orchestration in `src-tauri/src/services/managed_auth/{login,service,providers/xai}.rs`
- connection command in `src-tauri/src/commands/managed_auth.rs`
- preview admission in `src-tauri/src/services/managed_auth/connection_actions.rs`

[Managed Auth Core](./managed-auth.md) owns account/credential metadata, SecretRef material, and refresh CAS. [Managed Auth Login](./managed-auth-login.md) owns provider grants and backend login sessions. [Codex Provider Configuration](./codex-provider-configuration.md) owns Codex Provider TOML and its config-only third-party writer. [External Agent Auth](./external-agent-auth.md) owns Agent-card observation and handoff semantics. [Codex Request-Source Selection](./codex-source-selection.md) owns the shared selector and pure source-patch behavior. Never duplicate those owners or extend account operations to Provider-table writes.

## 2. Signatures

```text
request = {
  connectionId: mc1:<32-lowercase-hex>,
  expectedRevision: mr1:<64-lowercase-hex>,
  action: connect_account | switch_account | disconnect | refresh |
          restart | open_consumer | switch_to_official |
          adopt_external | reapply_account,
  accountId: ma1:<32-lowercase-hex> | null
}
async managed_auth_preview_connection_action({ request }) -> ManagedAuthConnectionActionPreview | ManagedAuthErrorDto
async managed_auth_apply_connection_action({ request, previewId? }) -> ManagedAuthMutationResult | ManagedAuthErrorDto
managed_auth_preview_account_removal({ request: { accountId, expectedRevision } }) -> ManagedAuthAccountRemovalPreview | ManagedAuthErrorDto
managed_auth_remove_account({ request: { previewId, accountId, expectedRevision } }) -> ManagedAuthMutationResult | ManagedAuthErrorDto
```

Renderer passes `accountId` for `connect_account`, `switch_account`, and `reapply_account`, and null for all other actions. `adopt_external` and `reapply_account` apply only to the Codex OpenAI slot. Account removal uses a separate preview and request shape. `switch_to_official` stays for wire compatibility only, never advertised or executed as an Auth file mutation. Request-source changes use the Provider Change Plan. Every positive result returns a freshly reread overview, and renderer never patches connections optimistically. Preview and apply validate before offloading the sync service via `tauri::async_runtime::spawn_blocking`, keeping credential locks, filesystem work, and the consumer coordinator's nested runtime bridge off the command thread. Join failures map to source-free `invalid_response`.

Consumer boundaries.

```text
codex::observe_codex_home(path) -> CodexManagedAuthObservation
codex::plan_codex_managed_auth_delta(live, target_subject, target_member) -> Result<Noop|AuthOnly, CodexDeltaError> // auth-file delta only
ManagedAuthService::apply_codex_handoff(selected, expected_rev, needs_restart) -> Result<CodexProjectionOutcome, ManagedAuthReasonCode>
ManagedAuthService::codex_resolution_preview(request) -> Result<(String, bool), Reason>
ManagedAuthService::resolve_external_codex(request, proof, needs_restart) -> Result<Option<CodexProjectionOutcome>, Reason>
codex::restore_unofficial_codex_selector(home, expected_revision) -> Result<bool, Reason>
codex::file_projection_enabled() -> true when generally available, unsupported effective stores still fail closed at plan time

grok::project_grok_native(home, store) -> Result<(), GrokStoreError>
grok::auth_provider_command_enabled() -> false until matching-host HIL
grok::file_projection_enabled() -> false until matching-host HIL

opencode::observe_auth_store(path) -> OpencodeAuthObservation
opencode::prepare_projection(path, provider, entry, expected_revision, owned_fingerprint?) -> Result<PreparedProjection, OpencodeAuthError>
PreparedProjection::publish() -> Result<AuthJsonWriteReceipt, OpencodeAuthError>
opencode::remove_projection(path, provider, expected_revision, owned_fingerprint) -> Result<AuthJsonWriteReceipt, OpencodeAuthError>
opencode::remove_capability(path, capabilityId, expectedRevision?) -> AuthJsonWriteReceipt | OpencodeAuthError
opencode::connection_summaries(observation, credentialRows, connectionRows, checkedAt) -> ManagedAuthConnectionSummary[]
OPENCODE_EXTERNAL_WRITE_HOT_RELOAD_PROVEN = false
CODEX_EXTERNAL_WRITE_HOT_RELOAD_PROVEN = false
```

## 3. Contracts

### Shared connection boundary

- Mutating connection actions require a native file-impact preview bound to the full request and resolved write/preserved paths. Process-local storage holds at most 32 five-minute UUID-v4 previews, and a newer preview for the same connection supersedes the old one. Apply consumes once. Missing, changed, expired, used, or redirected previews authorize no write. Refresh and restart need no file-write preview.
- Preview v1 holds `contractVersion`, `previewId`, `connectionId`, `expectedRevision`, `action`, `accountId`, `writeTargets`, `preservedPaths`, `canApply`, and `reasonCodes`. Display/backup paths are the narrow metadata exception in [Reversible User Configuration](./reversible-user-config.md). Overview and login snapshots contain no paths or credentials.
- OAuth completion saves an independent credential only. Even `connect_consumer` login waits for separate connection preview and confirmation before editing external files.
- Accounts and software connections are distinct. A ready credential does not prove consumer acceptance or use.
- Connection IPC is async while the service stays sync. Validate before `spawn_blocking`, run the full service inside that worker, and never pass secrets or native paths into async/renderer payloads to avoid blocking the command thread.
- Every connection request carries a syntactically valid `expectedRevision` with consumer-specific enforcement. OpenCode connect/switch/disconnect checks resolved JSON/SQLite store and revision under the writer lock and always publishes current store revision. Restart compares latest observation before updating metadata. Codex checks live auth revision under the auth writer lock, serializes with Provider mutation guard, and binds displayed revision to live config and auth observations.
- Consumer adapters receive secrets only in native code. Tokens, SecretRef, raw auth bytes, helper output, and provider sidecar details never cross IPC. Only impact/recovery DTOs disclose display paths, never renderer write destinations.
- Credential purpose and refresh owner are explicit. Never copy refresh lineage across Proxy, Codex, Grok, OpenCode, or Copilot to simulate connections.
- Store OAuth grants and independent `AuthorizationFence` in OS credential store. DB rows and restored backups never authorize refresh. Check owner, binding, and generation against native record. Missing, stale, or inaccessible evidence blocks use. Recheck the grant after each exchange before applying results. Unknown sent refreshes stay reserved, surface `refresh_outcome_unknown`, and never auto-retry. Local backoff and provider cooldown are separate states.
- File API success is insufficient. Readback, owner transfer, external pickup evidence, and recovery state determine status and outcome. Post-write restart evidence is consumer-specific. Codex checks Desktop and local app-server via `live_codex_requires_restart_for_app`, where only `NotRunning` or `NotInstalled` **and** no possible app-server clear the check. Inconclusive discovery, inspection failure, and untrusted targets keep it set. OpenCode lacks equivalent runtime proof. Locate pending connections from returned overview even when `pendingRestartConsumers` is empty.
- Mutation results return generated `operationId`, `outcome`, `overview`, `pendingRestartConsumers`, and `reasonCode`. `completed` allows null or `pending_restart`. `partial` and `failed` need a non-null closed reason. Keep refused operations distinct from uncertain writes. Lost responses grant no replay.
- Codex, Grok, and OpenCode summaries emit `target_id: None`, neither lifecycle install discovery nor missing-software evidence. `requestMode` observes current model source (`config.toml` for Codex) and does not alone prove `auth.json` rewrite.

### Codex managed connection

- Codex file-store projection is capability-gated by machine-checkable facts. Effective store must be unset/default-file or explicit file, with complete identity-matched ChatGPT auth material, revision CAS, journaled private atomic write, and exact auth readback. Real OAuth acceptance stays a separate release gate below.
- Effective defaults follow the pinned OpenAI Codex contract. Unset `cli_auth_credentials_store` means file and missing `model_provider` means openai. Explicit `auto`, `keyring`, `ephemeral`, unknown modes, or unreadable config stop before reading or fingerprinting `auth.json`, returning `authStatus=unavailable`, `credentialManager=unavailable`, `accountId=null`, `officialSessionPreserved=null`, `pendingRestart=false`, `native_projection_unavailable`, and only `refresh`. Keep request-source observation independent and never change store to file.
- Expose `accountId` only for a matching live binding outside a frozen handoff. Saved credentials may offer connect actions without naming a current account, and unbound logins or logouts never borrow that identity. New bindings are `checking` or `pending_restart`. Stored accounts, file matches, and cleared restart flags never prove first-request billing. Keep retired Health-only `unmanaged_native_session` absent.
- Auth and selector deltas are independent. A matching account leaves auth bytes unchanged yet may still require a selector write. Official connect/switch and disconnect use the bounded edits in [Codex Request-Source Selection](./codex-source-selection.md). Neither owns provider tables, model, MCP, or features, and disconnect never deletes `auth.json`.
- Auth projection takes the Codex Provider guard without calling a Provider writer or backfilling Provider rows. API-key-only preimages keep standard private backups under a checked write scope. Rotating credentials use `config::try_replace_rotating_auth`, never archived as ordinary undo material or restored after an uncertain rename, including when no prior file existed.
- Saved request-source changes are separate, explicitly confirmed Provider/Change Plan operations preserving auth bytes. Do not conflate a low-level auth swap with full official connection, which can also alter routing via the selector. Selected source and live pickup still need separate observations.
- Acquire provider lock, device-local handoff lock, and per-grant locks before changing owners. Outgoing native processes must be stopped. Persist intended generations, vault versions, destination identity, and document fingerprints before freezing both owners in one SQLite transaction. Omit tokens, document contents, and user paths from the intent. Failed comparison or zero affected rows aborts the transaction. Deletion, disconnect, and further handoffs stay blocked while an intent is outstanding.
- For managed A → B, the OS grant for B starts in `CodexReserved(operation)` and moves to `Transferring(operation)` before writing either file. Only that reservation proves an unstarted projection. If B may have been used and the original A file returns, restore verified A to Codex, keep B fenced, and mark B `requires_reauth`. A failed retirement must resume without enabling B. Test lost write receipt, selector recovery, missed retirement update, vault-ahead retry, and failed first freeze.
- A rotated outgoing grant can reach the vault before SQLite. Advance only the reserved generation after verifying the vault and exact live grant. On restart, reconcile from verified preimage or postimage at the original destination. Selector-only interruptions may compensate the selector after checking its recovery record, never replaying the auth document. Unrecognized edits keep owners unavailable, and only refresh requests reconciliation. Commit both final owners and the new binding before retiring the intent. Runtime pickup and first request still require separate evidence.
- Switching away from an active native grant or reapplying an account requires an unambiguous stopped runtime. `codex_exit_required` is a pre-write refusal. Recheck after publication. If outgoing handoff or reapplication now needs restart, preserve the outstanding intent and return `pending_restart`. Successful local projection stays partial while adoption is unverified. Return `partial_completion` when no restart is needed, including a still-bound slot after restart.
- `restart` acknowledges a pending transition without launching or killing a client. If running, retain `pending_restart`. Once stopped, reobserve the requested revision and move a bound slot to `checking` or an unbound slot to `disconnected`. `refresh` can reconcile an outstanding handoff.
- Disconnect clears the managed binding and preserves `auth.json`. Restoring a commented top-level selector previews `config.toml` as the write target. Under the Codex guard recheck storage and combined revision, then bind the verified config digest via `file_restore_scope` before `atomic_write`. A changed config stops disconnect before unbinding.

#### External Codex login or logout

1. Reject a changed combined revision with `external_change_detected` and discard the old preview. Replaced bindings report `disconnected`, null account ID, and no pending restart. Restrict choices to native-advertised actions. Cancel is local and issues no command.
2. Each choice gets its own preview. Keep proof native, bound to physical home, observation, old binding, selected and prior credential versions, and eligibility, recomputed under handoff and authority locks. Accept only verified absence or a complete matching ChatGPT document. Reject mixed API, agent, personal-token, or Bedrock material, changed files, and unavailable transfers before detaching anything. A shared workspace without verifiable membership on either side blocks both actions, returning `canApply=false` and `external_change_detected`, plus `identity_mismatch` for adoption, and rejects submission under the same guard.
3. `adopt_external` requires the prior binding, previews zero writes, and preserves both vendor files. Suspend the prior grant in the native store, then compare and detach its exact SQLite connection, marking the credential `requires_reauth` and retaining the accepted revision. If SQL fails after suspension, startup may finish detaching without restoring the grant. Replacing it needs a fresh confirmed login.
4. Adoption completes **local detachment only** and never imports, refreshes, or logs out the external session. An accepted external login at the same revision reports `native_only`, `officialSessionPreserved=true`, and `refresh`, optionally `reapply_account`. An accepted logout omits the retained-login marker. Any new external change requires fresh observation.
5. Reject a saved target with `unverified-v2` membership as `requires_reauth` before detaching anything. An external login change cannot repair that target. `reapply_account` requires the selected ready FyAgent-owned Codex grant. If the live login matches a managed identity, return `canApply=false` with `external_change_detected`, wait for explicit external logout, and reread. Otherwise disclose auth replacement and any selector change, detach any prior binding, and run guarded projection. Never claim control of an external grant from disk presence.

#### Uncertain first connection or reapplication

For a handoff without a managed outgoing grant, seeing the same prior login or absence after interruption does not prove publication never happened. Check original destination and native reservation. An unchanged active grant with no reservation and exact prior state may discard the unused intent. A matching transfer that reached the native store must be suspended even if the first SQLite freeze failed. Restore only a provably owned selector change, reread the pair, and retire the exact unbound incoming credential as `requires_reauth` before clearing the intent. Retain unresolved evidence when checks fail. Recovery never recreates an old login file.

#### Removing a managed account

Account preview ID (`mp1:` plus 32 lowercase hex digits) binds account revision, all reviewed credentials, and dependent connections, recomputed under the authority lock. Pending Codex handoffs block removal. Verify each slot before marking it deleted in the native store and revoked locally, then remove matching bindings and verify local grant and row removal. Preserve tombstones across interrupted cleanup and old DB restore.

Optional `removal` receipt reports `refresh`, `connections`, and `local` in order. Each starts `unknown` when attempted and becomes `completed` on verification, while unattempted later steps remain `not_started`. Partial receipts require fresh review before retry. `nativeSignOut=not_requested` and `serverRevocation=unsupported` are fixed. Local removal cannot certify vendor app sign-out or provider revocation.

### Grok fail-closed consumer

- `GROK_AUTH_PROVIDER_COMMAND_ENABLED` and `GROK_FILE_PROJECTION_PRODUCTION_ENABLED` stay `false` until matching-host helper/file-lock/home-selection HIL exists.
- Grok connections use a separate `purpose=grok_native` credential, never Proxy-resolved or copied from `purpose=proxy_upstream`.
- `project_grok_native` returns `Unsupported` while gated and writes no `auth.json`. New xAI consumer-purpose login for Grok is neither offered nor admitted while gated. Stored credentials remain available for safe account management without implying native login.
- Gated Grok summaries advertise only `refresh`. Stale account/pending metadata must not offer a failing disconnect or imply request source, preserved official session, pending restart, or native pickup. Request mode is `unknown`, provider label and preserved-session are null, and pending restart is false.
- Available Grok tooling keeps Agent Auth observation `handoff_only`, while unavailable tooling yields an unavailable observation. CLI installation, vault rows, and opening vendor pages are not verified Grok login evidence.

### OpenCode Desktop credential stores

- Resolve the Desktop data root without requiring a PATH CLI. Inspect the DB and full migration lineage before choosing a destination. Use `auth.json` for a missing default DB or verified legacy schema, and the credential table for verified v2 stores even when empty. Unknown schemas, incomplete migrations, multiple candidates, read-only paths, damage, and exhausted lock retries block writes. Never migrate, unlock, or fall back to stale JSON on DB errors.
- Closed keys are `openai`, `xai`, and `github-copilot`. Preserve unrelated providers, undecodable values, `wellknown` entries, and extra official fields outside the replacement.
- Env and `OPENCODE_AUTH_CONTENT` providers are not file rows. Never invent, delete, or claim to observe them through `auth.json`.
- Private Desktop sidecar and `OPENCODE_SERVER_PASSWORD` are not a control plane. Never scan, guess, persist, or probe loopback ports or passwords.
- Disclose the resolved store in the native preview. Credential-only rewrites use `backupPath: null` for rotating Codex and OpenCode secrets, leaving no replayable backup. JSON uses guarded private atomic replacement and readback. SQLite checks schema, integrity, and expected revision in an immediate transaction and edits only the selected integration. Stale revisions invalidate the preview and never overwrite a later writer.
- `consumer=opencode` creates an independent `purpose=opencode_provider` credential, rejecting Proxy/Codex/Grok/Copilot purposes. Fresh previews prove current store revision only. Connect needs an empty slot or verified native ownership record. Renewing a preview cannot overwrite or remove a replacement OAuth or API entry. Legacy proof binds path, provider, and canonical entry, and SQLite proof also checks row identity. Keep ownership evidence native.
- Unavailable OpenCode stores expose `refresh` only even with a ready independent credential. Exclude this target from provider-purpose choices until a fresh read confirms manual repair, and keep observation zero-write.
- External-write hot reload is unproven. Successful FyAgent writes stay `pending_restart` and never also emit `native_projection_unavailable`, which means the write itself was unavailable.
- Stage operations in the native provider slot before publishing. Connect reserves the independent grant and transfers ownership to `opencode` only after matching readback. Transfer CAS misses or repository errors can follow publication, so never report rollback or repeat writes. Reconcile at startup or before the next slot change. Unreadable stores never prove absence, and different entries never reactivate old local grants.
- Disconnect verifies the owned slot, removes only that entry, and confirms absence. Acknowledge pending empty slots only with matching receipts. Disconnected external grants need fresh authorization to reconnect.
- Managed Auth provides no Copilot login. Legacy Copilot rows without stable identity remain blocked and unprojected.

## 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| connection/account/revision malformed | reject before dispatch with no file or metadata mutation |
| sync connection service runs on Tauri command thread | contract regression, validate first then `spawn_blocking`, join failure maps to `invalid_response` |
| OpenCode write/delete/restart sees stale revision | reject, leave official file and metadata unchanged |
| Codex auth swap sees stale auth revision | reject with zero auth write |
| OpenCode offered Proxy/Codex/Grok/Copilot lineage | `provider_not_supported`, do not copy lineage |
| Codex lacks purpose-compatible ready credential | `target_selection_required` / unavailable, no vendor write |
| Codex effective store explicit auto/keyring/ephemeral/unknown | store unsupported, zero auth write |
| Codex/Grok/OpenCode summary has `target_id: None` | unbound to lifecycle install, not missing-install evidence |
| ready CodexNative credential while live identity differs | disconnected / saved-not-projected, not connected |
| Codex identity matches binding | honor pending restart and checking before connected |
| Codex preview no longer matches external login | `external_change_detected`, reread and preview allowed choice again |
| Connection preview expired, consumed, superseded, or redirected | `target_changed`, no replay |
| Codex switch/reapplication needs client exit before write | `codex_exit_required`, no publication, exit and review again |
| Codex transfer frozen with uncertain outcome | unavailable, refresh to reconcile, no automatic replay |
| Grok ready `grok_native` credential while projection unavailable | `unavailable` + `native_projection_unavailable`, not native pickup |
| Grok helper/file gate is false | `Unsupported` / `partial`, no vendor write |
| Proxy resolves `purpose=grok_native` | conflict, no refresh |
| OpenCode data dir exists without PATH CLI | observe resolved store without invoking CLI |
| OpenCode legacy JSON and default DB both absent | empty provider set if no conflicting storage evidence |
| OpenCode readback differs | report uncertainty, preserve external entry |
| OpenCode write/readback succeed with hot reload unproven | `completed` + `pending_restart`, overview marks pending, not `native_projection_unavailable` |
| Codex binding written and both runtime checks clear | partial until confirmed, binding stays checking |
| Codex client may still hold prior login after write | `pending_restart`, preserve outstanding handoff, reread after exit |
| Local removal interrupted after stopping refresh | preserve tombstones, report remaining stages independently |
| token, SecretRef, auth bytes, or helper output reaches DTO/log/DOM | security regression |
| Display paths appear outside impact/recovery metadata | security regression |
| Connection mutation lacks matching fresh single-use preview | reject before vendor write |
| Codex official connect/switch comments active top-level `model_provider` and keeps provider tables | required, deleting selector, rewriting to `openai`, or editing model/MCP/features/provider tables is a regression |
| Codex account change uncomments `model_provider` or adds second selector | contract regression |
| Codex disconnect leaves commented top-level `model_provider` | contract regression |

## 5. Good / Base / Bad Cases

- **Good** OpenCode updates only its owned `openai` entry, preserves unrelated keys, verifies readback and ownership, then reports `pending_restart`.
- **Good** Adopting an external Codex login leaves both files untouched, suspends the prior grant, and reports the retained native session.
- **Bad** Treating a fresh preview of another owner's OpenCode entry as delete authority, or triggering a second projection after a lost response.
- **Good** Codex A→B replaces `auth.json`. If top-level `model_provider` is active, official connect comments that line and keeps `[model_providers.*]` intact. Disconnect or a disconnected slot with it commented uncomments the same selector, and explicit unofficial source change uncomments without duplicating it. Stopped Desktop and no possible app-server clear the runtime check while connect/switch and disconnect yield distinct binding states.
- **Base** Clean OpenCode home without DB or JSON observes no providers and needs no CLI.
- **Base** Codex unset store and missing `model_provider` default to file and openai, while explicit keyring stays unavailable with zero writes.
- **Bad** Inferring Codex connected from credential presence alone, copying Proxy refresh tokens into OpenCode/Grok, treating CLI install as auth evidence, or calling a file write live without readback.

## 6. Tests Required

```bash
mise run rust:fmt:check
mise run rust:check
mise run rust:clippy
mise run rust:test -- managed_auth
mise run rust:test -- rotating_auth
mise run rust:test -- model_provider_line
mise run rust:test -- source_switch
mise run rust:test -- opencode
mise run typecheck
mise run test:unit -- tests/renderer/features/managed-auth.test.ts \
  tests/renderer/pages/agents/AgentAuthStatusPanel.test.tsx
```

Required assertions.

- Native command validates before `spawn_blocking`, keeps sync service off the IPC command thread, and maps join failure to `invalid_response`.
- Codex effective file defaults, independent auth/selector deltas (including matching-account selector-only writes), private backup/readback/CAS, and saved-not-projected status. Selector/source preservation assertions live in [Codex Request-Source Selection](./codex-source-selection.md).
- Previews bind account/action/revision/path, expire, supersede, and consume once. Missing confirmation or changed overrides write zero vendor bytes.
- Grok production gates stay false and write zero vendor bytes.
- Codex/Grok/OpenCode `target_id` is currently `None`.
- `codex_handoff_tests.rs` covers login/logout during preview, mixed-document preservation, interrupted detach, freeze errors and zero-row updates, unknown first publication then logout, guarded selector recovery, and retained native login. Verify file bytes, both ownership records, connection identity, restart evidence, and second recovery. Exercise final config check at disconnect plus earlier storage-mode recheck. Keep coverage for failed and zero-row owner changes both ways, destination drift, competing processes, and outstanding intents.
- `removal_tests.rs` covers post-preview changes, failed cleanup then fresh review, receipts never claiming native/upstream logout, late exchange results after deletion, and old DB restore against surviving OS records so neither revives the grant.
- `consumers/opencode/tests.rs` exercises both stores, missing files without CLI, migration uncertainty, busy/stale writes, unrelated changes, and replaced entries. Verify Unix `0600`, preservation of unrelated providers, `wellknown`, and unknown entries, and no replayable credential backup.
- `service.rs` covers OpenCode publication followed by owner CAS or connection persistence failure. On restart require matching readback before settling, unchanged vendor bytes during reconciliation, and a new grant after disconnect.
- Round-trip native mutation DTOs through the renderer parser, including stopped Codex projection, restart acknowledgement, pre-write exit refusal, and OpenCode `completed` with `pending_restart`. Missing reason on `partial` is a contract failure. Test app-server separately from Desktop detection and keep low-level file receipts conservative.
- Sidecar/password discovery stays absent, and DTO/log/DOM leak tests cover tokens, SecretRef, raw auth bytes, and helper output. Only explicit impact/recovery DTOs permit native display paths.
- Use synthetic grants and isolated roots in automated tests. The #503 acceptance gate stays open until redacted real-account OAuth evidence exists on **both macOS and Windows**, including client pickup and first request attribution. Mock IPC, native fixtures, and file readback alone cannot close it. Never store credentials or callback URLs in evidence.

## 7. Wrong vs Correct

**Wrong**

```text
select any ready account -> copy its refresh token into consumer auth.json
atomic_write Ok -> connected
atomic_write Ok -> always pending_restart even if Codex Desktop is not running
credential present -> Codex connected
official connect -> leave active model_provider = "OpenAI"
CODEX_FILE_PROJECTION_PRODUCTION_ENABLED=false forever
sync Tauri command -> blocking credential/file coordinator
```

**Correct**

```text
OpenCode selects a purpose-compatible credential under auth.json revision
consumer-specific write -> readback -> refresh-owner transfer
Codex runtime may hold old credentials, or OpenCode runtime unobserved -> pending_restart
Codex Desktop stopped + no possible app-server -> reread binding and pending state
Codex new binding -> checking until independent confirmation
external login changed -> discard preview -> reread -> new explicit choice
official connect -> comment first top-level model_provider, keep [model_providers.*]
disconnect / disconnected+commented -> uncomment the same selector, keep [model_providers.*]
unofficial source -> uncomment the same selector, never add a second model_provider line
Codex capability from effective store + complete material + readback
async Tauri command -> validate -> spawn_blocking(sync service) -> strict result
```
