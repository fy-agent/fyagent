# Managed Auth Consumer Projection Contract

## 1. Scope / Trigger

Read this contract before changing managed account connections to Codex, Grok
Build, or OpenCode Desktop; connection observation; native auth-file
projection; refresh-owner transfer; pending-restart behavior; or
`managed_auth_apply_connection_action`.

Primary owners:

- `src-tauri/src/services/managed_auth/consumers/codex/mod.rs`
- `src-tauri/src/services/managed_auth/consumers/codex/{auth_document,delta,observation,project,swap}.rs`
- `src-tauri/src/services/managed_auth/{codex_handoff,codex_handoff_target,codex_drift}.rs`
- `src-tauri/src/services/managed_auth/{opencode_handoff,removal}.rs`
- `src-tauri/src/services/auth_fence.rs` and `src-tauri/src/database/dao/managed_auth.rs`
- `src-tauri/src/services/managed_auth/consumers/grok.rs`
- `src-tauri/src/services/managed_auth/consumers/opencode.rs`
- `src-tauri/src/services/managed_auth/consumers/opencode/{ownership,sqlite,storage}.rs`
- consumer orchestration in
  `src-tauri/src/services/managed_auth/{login,service,providers/xai}.rs`
- the connection action in `src-tauri/src/commands/managed_auth.rs`
- preview admission in `src-tauri/src/services/managed_auth/connection_actions.rs`

[Managed Auth Core](./managed-auth.md) owns account/credential metadata,
SecretRef material and refresh CAS. [Managed Auth Login](./managed-auth-login.md)
owns provider grants and backend login sessions. Codex Provider TOML and its
config-only third-party writer are owned by
[Codex Provider Configuration](./codex-provider-configuration.md). Agent-card
observation and handoff semantics remain in
[External Agent Auth](./external-agent-auth.md).
The shared selector and pure source-patch behavior are owned by
[Codex Request-Source Selection](./codex-source-selection.md); do not duplicate
their implementation or extend account operations to Provider-table writes.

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
async managed_auth_preview_connection_action({ request })
  -> ManagedAuthConnectionActionPreview | ManagedAuthErrorDto
async managed_auth_apply_connection_action({ request, previewId? })
  -> ManagedAuthMutationResult | ManagedAuthErrorDto
managed_auth_preview_account_removal({ request: { accountId, expectedRevision } })
  -> ManagedAuthAccountRemovalPreview | ManagedAuthErrorDto
managed_auth_remove_account({ request: { previewId, accountId, expectedRevision } })
  -> ManagedAuthMutationResult | ManagedAuthErrorDto
```

The renderer sends an account ID for `connect_account`, `switch_account`
and `reapply_account`, and null for all other connection actions.
`adopt_external` and `reapply_account` are specific to the Codex OpenAI slot.
Account removal has a separate preview and request shape.
`switch_to_official` remains a wire compatibility value but is not advertised
or executed as an Auth file mutation. Request-source changes use the existing
Provider Change Plan. Every positive result contains a freshly
reread overview; the renderer does not patch a connection optimistically.
Connection preview and apply validate the request before offloading the
synchronous service call through `tauri::async_runtime::spawn_blocking`.
Keep credential locks, filesystem work and the consumer coordinator’s
nested runtime bridge off the command thread. A blocking-task
join failure maps to source-free `invalid_response`.

Consumer boundaries:

```text
codex::observe_codex_home(path) -> CodexManagedAuthObservation
codex::plan_codex_managed_auth_delta(live, target_subject, target_member)
  -> Result<Noop|AuthOnly, CodexDeltaError> // auth-file delta only
ManagedAuthService::apply_codex_handoff(selected, expected_rev, needs_restart)
  -> Result<CodexProjectionOutcome, ManagedAuthReasonCode>
ManagedAuthService::codex_resolution_preview(request) -> Result<(String, bool), Reason>
ManagedAuthService::resolve_external_codex(request, proof, needs_restart)
  -> Result<Option<CodexProjectionOutcome>, Reason>
codex::restore_unofficial_codex_selector(home, expected_revision) -> Result<bool, Reason>
codex::file_projection_enabled() -> true when capability is generally available;
  unsupported effective stores still fail closed at plan time

grok::project_grok_native(home, store) -> Result<(), GrokStoreError>
grok::auth_provider_command_enabled() -> false until matching-host HIL
grok::file_projection_enabled() -> false until matching-host HIL

opencode::observe_auth_store(path) -> OpencodeAuthObservation
opencode::prepare_projection(path, provider, entry, expected_revision, owned_fingerprint?)
  -> Result<PreparedProjection, OpencodeAuthError>
PreparedProjection::publish() -> Result<AuthJsonWriteReceipt, OpencodeAuthError>
opencode::remove_projection(path, provider, expected_revision, owned_fingerprint)
  -> Result<AuthJsonWriteReceipt, OpencodeAuthError>
opencode::remove_capability(path, capabilityId, expectedRevision?)
  -> AuthJsonWriteReceipt | OpencodeAuthError
opencode::connection_summaries(
  observation, credentialRows, connectionRows, checkedAt
) -> ManagedAuthConnectionSummary[]
OPENCODE_EXTERNAL_WRITE_HOT_RELOAD_PROVEN = false
CODEX_EXTERNAL_WRITE_HOT_RELOAD_PROVEN = false
```

## 3. Contracts

### Shared connection boundary

- Mutating connection actions require a native file-impact preview bound to
  the complete request and resolved write/preserved paths. The process-local
  store retains at most 32 five-minute UUID-v4 previews. A newer preview for
  the same connection supersedes the old one. Apply consumes exactly once;
  missing, changed, expired, used or redirected previews authorize no write.
  Refresh/restart acknowledgements do not require a file-write preview.
- The preview v1 contains `contractVersion`, `previewId`, `connectionId`,
  `expectedRevision`, `action`, `accountId`, `writeTargets`, `preservedPaths`,
  `canApply`, `reasonCodes`. File display paths and backup paths are the narrow
  metadata exception defined by [Reversible User Configuration](./reversible-user-config.md).
  Overview/login snapshots still contain no filesystem paths or credentials.
- OAuth completion saves an independent credential only. Even a
  `connect_consumer` login must wait for this separate connection preview and
  explicit confirmation before changing an external software file.

- A managed account and a software connection are separate resources. A ready
  credential does not prove that the consumer has accepted or is using it.
- The connection-action IPC boundary is asynchronous, but the service method
  remains synchronous. Validate before `spawn_blocking`; run the complete
  service call inside that worker; and never move secret material or native
  paths into an async/renderer payload merely to avoid blocking the command
  thread.
- Every connection request carries a syntactically valid `expectedRevision`,
  but enforcement is consumer-specific. OpenCode connect/switch/disconnect
  checks the resolved JSON or SQLite store and its current revision under
  the writer lock. Restart acknowledgement compares the latest observation
  before updating metadata. Codex compares the live auth revision under
  the auth writer lock and serializes with the Provider mutation guard.
  Its displayed revision binds both live config and auth observations.
  OpenCode always publishes the current store revision.
- Consumer adapters receive secret material only inside native code. Tokens,
  SecretRef, raw auth-file bytes, helper output and provider sidecar details
  never cross IPC. Only the explicit impact/recovery DTOs disclose display
  paths, never renderer-controlled write destinations.
- Credential purpose and refresh owner are explicit. Never copy one refresh
  lineage among Proxy, Codex, Grok, OpenCode, or Copilot to simulate a
  connection.
- Store OAuth grants and the independent `AuthorizationFence` in the OS
  credential store. A database row or a restored backup cannot authorize
  refresh. Check the current owner, binding and generation against the
  native record. Missing, stale or inaccessible evidence blocks use.
  Recheck the same grant after each exchange before applying any result.
  A sent refresh with unknown outcome stays reserved. Surface
  `refresh_outcome_unknown` and do not automatically retry.
  Local backoff and a provider-imposed cooldown are separate states.
- A successful file API call is not enough. Readback, owner transfer, external
  pickup evidence and recovery state jointly determine connection status and
  mutation outcome. After write/readback, restart evidence is consumer-specific.
  Codex checks Desktop and the local app-server via
  `live_codex_requires_restart_for_app`. Only `NotRunning` or `NotInstalled`
  **and** no possible app-server clear the runtime check. Inconclusive
  process discovery, inspection failure and untrusted targets keep it set.
  OpenCode has no equivalent runtime proof. Use the returned overview to
  locate pending connections, even when `pendingRestartConsumers` is empty.
- Mutation results carry a generated `operationId`, `outcome`, `overview`,
  `pendingRestartConsumers` and `reasonCode`. A `completed` result permits
  null or `pending_restart`. The renderer requires a non-null closed reason
  for `partial` and `failed`. Preserve the distinction between a refused
  operation and an uncertain write. A lost response grants no replay.
- Codex, Grok, and OpenCode summaries currently emit `target_id: None`. That is
  not lifecycle install discovery and is not evidence the software is missing.
  `requestMode` is observation of the consumer's current model source (for
  Codex, `config.toml`); it does not alone prove that managed auth rewrote
  `auth.json`.

### Codex managed connection

- Codex file-store projection is capability-gated by machine-checkable facts:
  effective store is unset/default-file or explicit file; complete identity-
  matched ChatGPT auth material, revision CAS, a journaled private atomic
  write and exact auth readback. These checks govern individual operations.
  Real OAuth acceptance remains a separate release requirement below.
- Effective defaults follow the pinned OpenAI Codex contract: unset
  `cli_auth_credentials_store` → file; missing `model_provider` → openai.
  Explicit `auto`, `keyring`, `ephemeral`, unknown modes and unreadable
  config stop observation before reading or fingerprinting `auth.json`.
  Return `authStatus=unavailable`, `credentialManager=unavailable`,
  `accountId=null`, `officialSessionPreserved=null`, `pendingRestart=false`,
  reason `native_projection_unavailable` and only `refresh`. Keep request
  source observation independent. Never change the store to file.
- Expose `accountId` only for a matching live binding outside a frozen
  handoff. Saved credentials can offer a connection action without naming a
  current account. An unbound login or logout must not borrow that identity.
  A new binding is `checking` or `pending_restart`. A stored account, a file
  match or a cleared restart flag cannot prove first-request billing.
  Keep the retired Health-only `unmanaged_native_session` field absent.
- Auth delta and selector delta are independent: a matching account leaves
  auth bytes unchanged but can still require a selector write. Official
  connect/switch and disconnect use the bounded edits in
  [Codex Request-Source Selection](./codex-source-selection.md). Neither
  operation owns provider tables, model, MCP or features; disconnect does not
  delete `auth.json`.
- Auth projection takes the existing Codex Provider guard but does not call a
  Provider writer or backfill credentials into Provider rows. An API-key-only
  preimage keeps the standard private backup under a checked write scope.
  Rotating credentials use `config::try_replace_rotating_auth`. Never archive
  them as ordinary undo material or restore old grants after an uncertain
  rename. The same rule applies when the previous file was missing.
- A saved request-source change is a separate, explicitly confirmed
  Provider/Change Plan operation and preserves auth bytes. Do not confuse a
  low-level auth swap with full official connection: the latter can also
  change routing through the selector. The actual selected source and live
  process pickup still require their own observations.
- Take the provider lock, a device-local handoff lock and the per-grant
  locks before changing owners. An outgoing native process must be stopped.
  Persist the intended generations, vault versions, destination identity and
  document fingerprints before freezing both owners in one SQLite transaction.
  No tokens, document contents or user paths belong in this intent. A failed
  comparison or zero affected rows must abort the transaction. Deletion,
  disconnect and further handoffs are blocked while an intent is outstanding.
- For managed A → B, the OS grant for B starts in
  `CodexReserved(operation)`. Move it to `Transferring(operation)` before
  writing either file. Only that reservation proves an unstarted projection.
  If B may have been used and the original A file returns, restore verified A
  to Codex, keep B fenced and mark B `requires_reauth`. A failed retirement
  must resume without enabling B. Test a lost write receipt, selector recovery,
  a missed retirement update, a vault-ahead retry and a failed first freeze.
- A rotated outgoing grant can reach the vault before SQLite. Advance only
  the reserved generation after verifying the vault and exact live grant.
  On restart, reconcile from a verified preimage or postimage at the original
  destination. A selector-only interruption can compensate the selector after
  checking its recovery record. Never replay the auth document. Unrecognized
  edits keep owners unavailable. Only refresh can request reconciliation.
  Commit both final owners and the new binding together before retiring the
  intent. Runtime pickup and the first request still need separate evidence.
- Before switching away from an active native grant or reapplying an
  account, require an unambiguous stopped runtime. `codex_exit_required`
  is a pre-write refusal. Check again after publication. If an outgoing
  handoff or reapplication now needs restart, preserve the outstanding
  intent and return `pending_restart`. A successful local projection
  remains partial while adoption is unverified. Return `partial_completion`
  when no restart is needed, including a still-bound slot after restart.
- `restart` acknowledges a pending transition. It does not launch or kill a
  client. If still running, retain `pending_restart`. Once stopped, reobserve
  the requested revision and move a bound slot to `checking`, or an unbound
  slot to `disconnected`. `refresh` can reconcile an outstanding handoff.
- Disconnect clears the managed binding and preserves `auth.json`. When a
  commented top-level selector is restored, preview `config.toml` as the
  write target. Under the Codex guard recheck storage and combined revision,
  then bind the verified config digest through `file_restore_scope` before
  `atomic_write`. A changed config stops the disconnect before unbinding.

#### External Codex login or logout

1. Reject a changed combined revision with `external_change_detected`.
   Discard the old connection preview. For a replaced binding report
   `disconnected`, null account ID and no pending restart. Restrict choices
   to native-advertised actions. Cancel is local and issues no command.
2. Each choice gets its own preview. Keep the proof native, bound to the
   physical home, observation, old binding, selected and previous credential
   versions, and eligibility. Recompute it under the handoff and authority
   locks. Accept only verified absence or a complete, matching ChatGPT
   document. Reject mixed API, agent, personal-token or Bedrock material,
   changed files and unavailable transfers before detaching anything.
   A shared workspace without verifiable membership on either side blocks
   both actions. Return `canApply=false` and `external_change_detected`, plus
   `identity_mismatch` for adoption. Reject submission under the same guard.
3. `adopt_external` requires the previous binding. Preview zero writes and
   preserve both vendor files. Suspend the previous grant in the native
   store, then compare and detach its exact connection in SQLite, marking
   the credential `requires_reauth`. Retain the accepted revision. If SQL
   failed after suspension, startup can finish that detach without restoring
   the grant. A fresh confirmed login is required to replace it.
4. Adoption completes **local detachment only**. Never import, refresh or
   log out the external session. An accepted external login at the same
   revision reports `native_only`, `officialSessionPreserved=true` and
   `refresh`, optionally `reapply_account`. An accepted logout has no
   retained-login marker. A new external change needs fresh observation.
5. `reapply_account` requires the selected ready FyAgent-owned Codex grant.
   If the live login matches a managed identity, return `canApply=false`
   with `external_change_detected`. Wait for explicit external logout and
   reread. Otherwise disclose auth replacement and any selector change,
   detach the old binding if present and use the ordinary guarded projection.
   Never acquire control of the external grant from its presence on disk.

#### Uncertain first connection or reapplication

For a handoff without a managed outgoing grant, finding the same prior
login or absence after interruption cannot establish that publication never
happened. Check the original destination and native reservation. An unchanged
active grant with no reservation and the exact prior state can discard the
unused intent. A matching transfer that reached the native store must be
suspended even if the first SQLite freeze failed. Restore only a provably
owned selector change, reread the pair and retire the exact unbound incoming
credential as `requires_reauth` before clearing the intent. Keep unresolved
evidence if checks fail. Recovery never recreates an old login file.

#### Removing a managed account

The account preview ID (`mp1:` plus 32 lowercase hex digits) binds the
account revision, all reviewed credentials and their dependent connections.
Recompute it under the authority lock. A pending Codex handoff blocks
removal. Verify each slot before marking it deleted in the native store and
revoked locally. Then remove matching bindings and verify local grant and row
removal. Preserve tombstones across interrupted cleanup and old DB restore.

The optional `removal` receipt reports `refresh`, `connections` and `local`
in order. Each starts unknown when attempted and advances to `completed` on
verification. Later unattempted steps remain `not_started`. A partial receipt
requires fresh review before retry. `nativeSignOut=not_requested` and
`serverRevocation=unsupported` are fixed. Local removal cannot certify that
the vendor application signed out or the provider revoked authorization.

### Grok fail-closed consumer

- `GROK_AUTH_PROVIDER_COMMAND_ENABLED` and
  `GROK_FILE_PROJECTION_PRODUCTION_ENABLED` remain `false` until matching-host
  helper/file-lock/home-selection HIL exists.
- A Grok connection uses a separate `purpose=grok_native` credential. It is
  never Proxy-resolved and is not copied from `purpose=proxy_upstream`.
- `project_grok_native` returns `Unsupported` while the gate is closed and
  writes no `auth.json`. New xAI consumer-purpose login for Grok is not offered
  or admitted while the projection is gated. Existing stored credentials remain
  available for safe account management without implying a native login.
- Gated Grok summaries advertise only `refresh`; old account/pending metadata
  must not offer a failing disconnect or imply current request source, preserved
  official session, pending restart or native pickup. Request mode is `unknown`,
  provider label/preserved-session are null, and pending restart is false.
- When Grok tooling is available, Agent Auth observation stays
  `handoff_only`; unavailable tooling yields an unavailable observation. In
  neither case are CLI installation, a vault row, or opening a vendor page
  verified Grok login evidence.

### OpenCode Desktop credential stores

- Resolve the Desktop data root without requiring a PATH CLI. Inspect the
  database and its complete migration lineage before choosing the destination.
  Use `auth.json` for a missing default DB or the verified legacy schema.
  Verified v2 stores use the credential table, even when it is empty.
  Unknown schemas, incomplete migrations, multiple candidates, read-only
  paths, damage and exhausted lock retries block writes. Never migrate,
  unlock or fall back to stale JSON on a database error.
- Closed file keys are `openai`, `xai`, and `github-copilot`. Preserve every
  unrelated provider, undecodable value, `wellknown` entry, and extra official
  field not owned by the replacement operation.
- Environment/`OPENCODE_AUTH_CONTENT` providers are not file rows. Do not
  invent, delete, or claim to observe them through `auth.json`.
- The private Desktop sidecar and `OPENCODE_SERVER_PASSWORD` are not a control
  plane. Do not scan, guess, persist, or probe loopback ports/passwords.
- Show the resolved store in the native preview. Credential-only rewrites
  use `backupPath: null` for rotating Codex and OpenCode secrets. Do not
  leave a replayable backup. JSON uses guarded private atomic replacement
  and readback. SQLite checks the schema, integrity and expected revision
  inside an immediate transaction and changes only the selected integration.
  A stale revision invalidates the preview. Never overwrite a later writer.
- `consumer=opencode` creates an independent
  `purpose=opencode_provider` credential. Proxy/Codex/Grok/Copilot purposes are
  rejected. A fresh preview proves a current store revision only. Connect
  requires an empty slot or a verified native ownership record. A replacement
  OAuth or API entry cannot be overwritten or removed by renewing the preview.
  The legacy proof binds the path, provider and canonical entry. The SQLite
  proof also checks row identity. Keep all ownership evidence native.
- An unavailable OpenCode store exposes refresh only, even if an independent
  ready credential exists. Provider-purpose choices exclude this target until a
  fresh read confirms manual repair; observation itself writes zero bytes.
- External-write hot reload is not proven. A successful FyAgent write remains
  `pending_restart`; do not also emit `native_projection_unavailable`, which
  means the write itself was unavailable.
- Stage an operation in the native provider slot before publishing. Connect
  reserves the independent grant and transfers ownership to `opencode` only
  after matching readback. A transfer CAS miss or repository error can
  follow publication. Do not report rollback or repeat the write. Reconcile
  at startup or before the next slot change. An unreadable store cannot
  prove absence. A different entry cannot reactivate the old local grant.
- Disconnect verifies the owned slot, removes only that entry and confirms
  absence. Acknowledge a pending empty slot only with its matching receipt.
  A disconnected external grant needs fresh authorization to reconnect.
- Copilot login is not provided by Managed Auth. A legacy Copilot row without
  stable identity remains blocked and must not be projected.

## 4. Validation & Error Matrix

| Condition                                                                                             | Required result                                                                                                          |
| ----------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------ |
| connection/account/revision is malformed                                                              | reject before dispatch; no file or metadata mutation                                                                     |
| synchronous connection service runs directly on the Tauri command thread                              | contract regression; validate first, then use `spawn_blocking`; map join failure to `invalid_response`                   |
| OpenCode write/delete/restart sees a stale revision                                                   | reject; leave the official file and connection metadata unchanged                                                        |
| Codex auth swap sees a stale auth revision                                                            | reject; zero auth write                                                                                                  |
| OpenCode is offered Proxy/Codex/Grok/Copilot lineage                                                  | `provider_not_supported`; do not copy lineage                                                                            |
| Codex has no purpose-compatible ready credential                                                      | `target_selection_required` / unavailable; no vendor file write                                                          |
| Codex effective store is explicit auto/keyring/ephemeral/unknown                                      | store unsupported; zero auth write                                                                                       |
| Codex/Grok/OpenCode summary has `target_id: None`                                                     | slot is unbound to a lifecycle install; not missing-install evidence                                                     |
| ready CodexNative credential while live identity differs                                              | disconnected / saved-not-projected; not connected                                                                        |
| Codex identity matches the binding                                                                    | honor pending restart and checking before reporting connected                                                            |
| Codex preview no longer matches the external login                                                    | `external_change_detected`, reread and preview an allowed choice again                                                   |
| Connection preview expired, consumed, superseded or redirected                                        | `target_changed`, no replay                                                                                              |
| Codex switch or reapplication needs client exit before writing                                        | `codex_exit_required`, no publication, exit and review again                                                             |
| Codex transfer frozen and outcome uncertain                                                           | unavailable, refresh for reconciliation, no automatic replay                                                             |
| Grok has a ready `grok_native` credential while projection is unavailable                             | current summary is `unavailable` + `native_projection_unavailable`; not native pickup                                    |
| Grok helper/file gate is false                                                                        | `Unsupported` / `partial`; no vendor file write                                                                          |
| Proxy tries to resolve `purpose=grok_native`                                                          | conflict; no refresh                                                                                                     |
| OpenCode data dir exists but PATH CLI does not                                                        | observe the resolved store without invoking a CLI                                                                        |
| OpenCode legacy JSON and default DB are both absent                                                   | empty provider set if no conflicting storage evidence exists                                                             |
| OpenCode readback differs                                                                             | report uncertainty and preserve the external entry                                                                       |
| OpenCode write and readback succeed while hot reload is unproven                                      | `completed` + `pending_restart`; returned overview marks the connection pending; not `native_projection_unavailable`     |
| Codex binding written and both runtime checks clear                                                   | partial until confirmed, binding remains checking                                                                        |
| Codex client may still be using the previous login after writing                                      | `pending_restart`, preserve any outstanding handoff and reread after exit                                                |
| Local removal interrupted after stopping refresh                                                      | preserve tombstones and report the remaining stages independently                                                        |
| token, SecretRef, auth bytes, or raw helper output reaches DTO/log/DOM                                | security regression                                                                                                      |
| Display paths arrive outside explicit impact/recovery metadata                                        | security regression                                                                                                      |
| Connection mutation lacks a matching fresh single-use preview                                         | reject before vendor write                                                                                               |
| Codex official connect/switch comments an active top-level `model_provider` and keeps provider tables | required; deleting the selector, rewriting it to `openai`, or editing model/MCP/features/provider tables is a regression |
| Codex account change uncomments `model_provider` or inserts a second selector                         | contract regression                                                                                                      |
| Codex disconnect leaves a commented top-level `model_provider` in place                               | contract regression                                                                                                      |

## 5. Good / Base / Bad Cases

- **Good** OpenCode updates only its owned `openai` entry, preserves unrelated
  keys, verifies readback and ownership, then reports `pending_restart`.
- **Good** Adopting an external Codex login leaves both files unchanged,
  suspends the previous grant and reports the retained native session.
- **Bad** A fresh preview of someone else's OpenCode entry is treated as
  authority to delete it, or a lost response triggers a second projection.
- **Good:** Codex A→B replaces the auth file; if the live top-level
  `model_provider` is active, official connect comments that one line and
  leaves `[model_providers.*]` intact. Disconnect or a disconnected slot with
  that line still commented uncomments the same selector. An explicit unofficial
  source change also uncomments it instead of duplicating it. A stopped
  Desktop and no possible app-server clear the runtime check.
  Connect/switch and disconnect still produce different binding states.
- **Base** A clean OpenCode home without a database or JSON file has no
  observed providers. No CLI is needed.
- **Base:** Codex unset store and missing `model_provider` are effective file
  and openai; explicit keyring remains unavailable with zero write.
- **Bad:** infer Codex connected from credential presence alone, copy a Proxy
  refresh token into OpenCode/Grok, treat CLI installation as auth evidence, or
  paint a file write as a live connection without readback evidence.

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

Required assertions:

- the native command validates before `spawn_blocking`, does not run the
  synchronous service on the IPC command thread, and maps blocking-task join
  failure to `invalid_response`;
- Codex effective file defaults, independent auth/selector deltas (including
  matching-account selector-only writes), private backup/readback/CAS and
  saved-not-projected status; selector/source preservation assertions belong
  to [Codex Request-Source Selection](./codex-source-selection.md);
- previews bind account/action/revision/path, expire, supersede and consume
  once; absent confirmation or changed overrides authorize zero vendor writes;
- Grok production gates remain false and write zero vendor bytes;
- Codex/Grok/OpenCode `target_id` is currently `None`;
- `codex_handoff_tests.rs` covers login and logout during preview, preservation
  of mixed documents, interrupted detach, freeze errors and zero-row updates,
  unknown first publication followed by logout, guarded selector recovery and
  a retained native login. Check file bytes, both ownership records, connection
  identity, restart evidence and a second recovery. Exercise the last config
  comparison at disconnect as well as the earlier storage-mode recheck.
  Retain coverage for failed and zero-row owner changes in both directions,
  destination drift, competing processes and an outstanding intent.
- `removal_tests.rs` covers changes after preview, a failed cleanup followed
  by fresh review, and a receipt that never claims native or upstream logout.
  Also exercise late exchange results after deletion and old database
  restore against the surviving OS record. Neither may revive the grant.
- `consumers/opencode/tests.rs` exercises both stores, missing files and no
  CLI, migration uncertainty, busy or stale writes, unrelated changes and
  replaced entries. Verify Unix `0600`, preservation of unrelated providers,
  `wellknown` and unknown entries, and no replayable credential backup.
- `service.rs` covers OpenCode publication followed by owner CAS failure or
  connection persistence failure. On restart require matching readback before
  settling, unchanged vendor bytes during reconciliation and a new grant
  after disconnect.
- Round-trip native mutation DTOs through the renderer parser, including a
  stopped Codex projection, restart acknowledgement, pre-write exit refusal
  and OpenCode `completed` with `pending_restart`. A missing reason on a
  partial result is a contract failure. Test the app-server separately from
  Desktop detection and keep the low-level file receipt conservative.
- native sidecar/password discovery stays absent, and DTO/log/DOM leak tests
  cover tokens, SecretRef, raw auth bytes and helper output; only the explicit
  impact/recovery DTO permits native-owned display paths;
- Use synthetic grants and isolated roots for automated tests. The #503
  acceptance gate remains open until redacted real-account OAuth evidence
  exists on **both macOS and Windows**, including client pickup and first
  request attribution. Mock IPC, native fixture tests and file readback
  alone cannot close it. Do not store credentials or callback URLs in evidence.

## 7. Wrong vs Correct

Wrong:

```text
select any ready account -> copy its refresh token into consumer auth.json
atomic_write Ok -> connected
atomic_write Ok -> always pending_restart even if Codex Desktop is not running
credential present -> Codex connected
official connect -> leave active model_provider = "OpenAI"
CODEX_FILE_PROJECTION_PRODUCTION_ENABLED=false forever
sync Tauri command -> blocking credential/file coordinator
```

Correct:

```text
OpenCode selects a purpose-compatible credential under auth.json revision
consumer-specific write -> readback -> refresh-owner transfer
Codex runtime may hold old credentials, or OpenCode runtime unobserved -> pending_restart
Codex Desktop stopped + no possible app-server -> reread binding and pending state
Codex new binding -> checking until independent confirmation
external login changed -> discard preview -> reread -> new explicit choice
official connect -> comment first top-level model_provider; keep [model_providers.*]
disconnect / disconnected+commented -> uncomment the same selector; keep [model_providers.*]
unofficial source -> uncomment the same selector; never a second model_provider line
Codex capability from effective store + complete material + readback
async Tauri command -> validate -> spawn_blocking(sync service) -> strict result
```
