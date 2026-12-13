# Change Plan Typed Executor

## 1. Scope / Trigger

This contract owns the reusable execution layer above the canonical local-only
Change Plan schema-v20 ledger. Use it when adding an operation adapter,
execution phase, idempotency/cancellation behavior, job event, partial result,
or crash-recovery rule.

The current registered operations are `codex_provider_switch`,
`codex_provider_upsert_and_switch`, and `workbuddy_models_save`. The executor
must not become an arbitrary workflow engine: no shell command, script, caller
path, raw Provider definition, network action, or dynamic write target may be
supplied by the renderer or stored in the ledger. Upsert holds the intended
Provider in a process-private draft keyed by `planId`; WorkBuddy save holds the
intended `SaveWorkBuddyModelsRequest` (including API Key) the same way. The
public plan and SQLite row stay credential-free. API keys and overwrite tokens
never appear in plan, job, event, or log payloads.

Schema v20 remains canonical. `change_plans`, `change_jobs`, and
`change_job_events` stay local-only and are not redefined by executor changes.
Renderer preview/apply presentation, Query-owned job observation, and
Models/Auth workflow placement are defined by
[Change Plan Workspaces](../frontend/change-plan-workspaces.md); that UI
contract does not redefine native execution authority.

## 2. Signatures

### Tauri commands

```text
create_codex_provider_switch_plan(targetProviderId) -> ChangePlan
create_codex_provider_upsert_plan(request) -> ChangePlan
create_workbuddy_save_plan(request) -> ChangePlan
create_workbuddy_subscription_plan(request) -> ChangePlan
apply_change_plan(planId, planDigest) -> ApplyChangePlanOutcome
cancel_change_job(jobId) -> CancelChangeJobOutcome
get_change_job(jobId) -> ChangeJobSnapshot
list_recoverable_change_jobs() -> ChangeJobSnapshot[]
read_change_plan_receipts(input: { operation, planId?, beforePlanId? }) -> ChangeReceiptPage
```

Apply accepts exactly `planId + planDigest`. Cancel accepts exactly `jobId`.
Neither command accepts an operation body, path, command, secret, or target
configuration. `create_workbuddy_save_plan` is zero-write; it inspects
`models.json` without taking the WorkBuddy write lock.

### Event hint

```text
change-job://updated -> { jobId, eventSeq }
```

The event is only a cursor hint. Consumers must call `get_change_job`; the
event never carries the full snapshot.

### Adapter contract

The private registered adapter owns typed `inspect`, `plan`, `precheck`,
`snapshot`, `managed_write`, `verify`, and `compensation_capability` methods.
Codex switch and upsert share `CodexExecutionAdapter` and this closed
execution contract; only `adapterId` / `operationType` differ. WorkBuddy save
is a separate adapter and apply path that reuses the same phase machine,
admission, and `persist_transition` helpers. It is not a third
`CodexExecutionAdapter` variant.

Resource sets are operation-scoped. Codex keeps the four-kind read set and
three-kind write set below. WorkBuddy `readSet` and `writeSet` are
`work_buddy_models_config`, `work_buddy_backup`.

```text
adapterId          = codex_provider_switch
                     | codex_provider_upsert_and_switch
                     | workbuddy_models_save
adapterVersion     = 1
operationType      = same as adapterId
phases             = precheck -> snapshot -> managed_write -> readback -> finalize
Codex readSet      = provider_db_current, device_current,
                     target_definition, codex_live_projection
Codex writeSet     = provider_db_current, device_current, codex_live_projection
WorkBuddy readSet  = work_buddy_models_config, work_buddy_backup
WorkBuddy writeSet = work_buddy_models_config, work_buddy_backup
idempotencyScope   = plan
cancelMode         = before_managed_write
compensationMode   = writer_owned_rollback
faultPoints        = before_managed_write,
                     after_managed_write_before_record
```

## 3. Contracts

### Grok managed Codex source admission

- Codex switch admits a managed xAI source only when its explicit bound vault
  record is ready, has Proxy purpose/consumer, and is FyAgent-owned. Recheck on
  plan creation and apply; JSON token-file existence grants no capability.
- The closed managed shape has an empty auth object, selected `xai` provider,
  local Responses wire protocol, canonical Grok CLI subscription base URL and
  an explicit bounded model. The native proxy converts to the vendor's Chat
  Completions protocol; the local wire declaration is not the upstream protocol.
  Credentials remain in the vault. Preview uses the same local proxy projection
  as the existing Provider writer; apply starts/adopts that listener and retains
  target rollback and readback. No fourth adapter or new schema is introduced.
- A plan/configuration success proves native configuration, not live upstream
  quota consumption. Synthetic vault + loopback upstream integration is separate
  from actual subscription and Windows acceptance evidence.

### Wire version and phase model

- `CHANGE_PLAN_CONTRACT_VERSION = fyagent-change-plan/v2`.
- Wire-contract and adapter versions are independent axes. The current Codex
  adapter is the first registered implementation (`adapterVersion=1`); a wire
  contract revision alone does not imply an adapter-version bump.
- New jobs expose exactly five phases: `precheck`, `snapshot`,
  `managed_write`, `readback`, `finalize`.
- Step status is closed to `pending`, `running`, `succeeded`, `failed`,
  `compensating`, `compensated`, `skipped`.
- Existing v1 persisted `apply`/`reconcile` values remain decode-only legacy
  variants. DAO readback normalizes them to `managed_write`/`finalize` and adds
  a skipped `snapshot=legacy_not_recorded`; it does not rewrite the stored row.

### Idempotency

- `jobId` is the execution ID.
- `planId` is the idempotency key; `change_jobs.plan_id` remains UNIQUE.
- A repeated apply with the same exact digest and current v2 contract returns
  `kind=idempotent_replay` with the existing job and invokes the Provider
  writer zero additional times.
- A different digest is `invalid_digest`; an old contract/adapter is `stale`.
- Concurrent duplicates converge to one admitted job and one or more
  idempotent replays. They never create a second side effect.

### Match the writer selected during preview

Derive the switch intent from native admission. A normal saved Codex row uses
the direct in-memory plan, previous row and the same login-dependent route
stamp as the writer. Do not repair stale device preferences or publish a model
catalog to obtain a preview. A reviewed palette selection uses the narrow
quick-setup patch even for an existing non-reserved row. Check the same intent
again at preflight and readback. Preserve the subscription and takeover
branches. Do not erase an authentication-mode difference to force a match.

### Bind GUI confirmation to the reviewed Codex file

Keep one bounded, process-private ticket per GUI preview. A ticket owns the
optional save draft, the file path, the exact byte version including absence,
and protected structural views of the base and proposal. Protect TOML keys and
values with a process-only key. Only an opaque random revision participates
in the durable baseline. Never persist the raw document, credentials or a
standalone digest of the input file for this comparison. Expire tickets with
the plan, evict oldest first at capacity and discard the draft with the ticket.
Header approval also requires its native authorization. Palette approvals
retain their own project scope and narrower file checks.

Resolve a consumed plan from its receipt first. Claim a valid, unused ticket
before parsing live inputs, including when parsing fails. A missing ticket or
conflicting edit requires a new preview. If disjoint edits can be preserved,
offer a fresh preview based on the current file. An old approval never
authorizes writing the merged proposal. Never infer array identity by position.

Check the same file version after admission, during writer planning and before
publication. A reviewed quick setup must preserve unrelated MCP edits and
comments on existing fields. Do not run tool inventory synchronization as a
side effect. A separate process can still edit a file after the last check.
Verify the resulting state and never claim rollback from route equality alone.

### Recovering a missing first response

The first reply may be lost after admission or after finalization. The renderer
may know only the plan ID, or no volatile identifiers after a restart. Use
`read_change_plan_receipts` with a closed operation and either an exact plan ID,
an older-page cursor or neither. Exact lookup and pagination are mutually
exclusive. The native query joins consumed plans to their admitted jobs,
including terminal outcomes, in a single read transaction. Present the ten
newest entries first. Return the last visible plan ID as the cursor only when
more matching entries exist. Never substitute a different result on a miss.

Scope ordinary application receipts to the current GUI contract. Header
approvals are visible only for the matching Codex save operation. Project
command palette receipts retain their separate native scope. Match the job's
plan, target, operation and resource set before presentation. A history read
never applies, reconciles, cancels, acknowledges or advances a job. Only the
existing explicit recovery flow may reconcile pending jobs. Identical
observations must preserve the event sequence and timestamps. Missing or invalid
evidence leaves the outcome unknown. Test a discarded response after one real
isolated write, a read-only database reopened in another process, cross-scope
lookup, tampered targets and a page boundary with identical timestamps.

### Cancellation and schema-v20 persistence

- An in-memory execution gate has one commit-point race: cancellation may win
  only before `managed_write` is claimed.
- `accepted` cancellation persists `resultCode=cancelled_before_write`, marks
  managed write/readback skipped, and invokes the writer zero times.
- Schema v20's SQLite status CHECK is immutable and does not contain
  `cancelled`. The durable row therefore stores coarse `status=failed` plus
  `result_code=cancelled_before_write`; DAO projection derives public
  `status=cancelled`.
- After managed-write claim, cancel returns `commit_point_passed` and cannot
  hide or roll back an in-flight write.
- The cancellation gate is process-local. If cancellation wins but the process
  is lost before the executor commits the terminal cancellation snapshot, the
  durable ledger still proves only a pre-write interruption. Recovery therefore
  reports `interrupted_before_write`, never fabricates a persisted
  `cancelled_before_write` record, and still invokes the writer zero times.

### Durable transitions and partial truth

- Every observable transition updates the snapshot and appends its event in
  one SQLite transaction before the event hint is emitted.
- `get_change_job` must return an active snapshot without waiting on the
  Provider mutation guard when the execution is known active.
- `partialResult` is derived from durable step/resource state, never stored as
  a second truth. It may contain only phase/resource enums and closed manual
  action codes (`retry_readback`, `review_configuration`).
- A confirmed writer-owned rollback marks `managed_write=compensated`.
  Current Codex has no generic undo executor.
- Adapter error classes must describe facts the executor can actually prove.
  The current Provider writer does not expose retryability, so writer-returned
  failures use `writer_failed`; do not infer `transient` or `permanent` from a
  collapsed writer error. `unknown_outcome` is reserved for execution/readback
  uncertainty, while executor-level cancellation/interruption is represented
  by its result code rather than misclassified as an adapter error.

### Crash recovery

- `managed_write=running` is committed before invoking the existing Provider
  writer.
- Recovery never calls `managed_write` and never replays the Provider writer.
- If process loss occurs before managed write and readback confirms the
  baseline, result is `interrupted_before_write`.
- If process loss occurs after the writer and readback confirms the target,
  result is warning `recovered_target_reached`.
- Mixed or unavailable authority remains `recovery_required`; confirmed
  writer-owned baseline restoration remains a failed execution with
  `writer_failed_baseline_restored`.

### Security and ownership

- Provider mutation remains owned by the existing lock-held Provider writer;
  the executor does not implement a second writer. WorkBuddy apply never takes
  the Codex Provider mutation lock. It takes the existing WorkBuddy tokio
  Mutex via `blocking_lock()` on the `spawn_blocking` apply path, then calls
  `save_workbuddy_models_at_locked`. If the first call returns
  `overwrite_confirmation_required`, apply retries once with that token while
  still holding the lock. The overwrite token never leaves the adapter. A
  successful WorkBuddy write returns `WriterReceipt { live_config_changed: false }`
  and `restartExpectation=not_required`. Reserved `targetProviderId` is
  `fyagent-v2-workbuddy-models`. Plan inspect is read-only. Risks always include
  `local_configuration_write`; when existing model IDs would be updated, add
  `existing_model_ids_will_be_updated`. WorkBuddy classify compares models.json
  revision/content digest and backup digest against the stored baseline. Writer
  failure plus restored baseline is `writer_failed_baseline_restored` with
  recovery succeeded. The adapter must not restore a backup merely because a
  writer returned an error: validation/read failures may precede all writes,
  and the backup may belong to an earlier successful operation. Native writer
  compensation is bound to its exact preimage/publication and preserves later
  external edits. Revision drift before admit is `stale`.
- Plan/job/event/partial/error DTOs remain credential- and path-free.
- Codex upsert verification reads the persisted Provider first, so successful
  saves are judged from the authoritative row. Only `TargetNotFound` may fall
  back to inspecting the frozen intended Provider to classify an unchanged
  baseline after a failed create that never inserted. Database/readback errors
  do not use that fallback and remain failures; the draft is not evidence that
  a Provider was persisted.
- SecretRef integration is separate. A secret-blocked target fails closed
  before admission/writer invocation.
- WebDAV continues to skip and locally preserve all three Change Plan tables.

## 4. Validation & Error Matrix

| Condition                                           | Required result                                                                       |
| --------------------------------------------------- | ------------------------------------------------------------------------------------- |
| unknown adapter/operation/resource/cancel enum      | Reject at Rust registry or renderer strict parser; do not execute                     |
| same plan + same digest after admission             | Return existing execution as `idempotent_replay`; writer +0                           |
| same plan + changed digest                          | `invalid_digest`; writer +0                                                           |
| old contract/adapter after executor version change  | `stale`; writer +0                                                                    |
| cancel wins before managed-write claim              | `cancelled_before_write`; public `cancelled`; stored v20 status stays legal; writer 0 |
| cancel arrives after managed-write claim            | `commit_point_passed`; execution continues authoritatively                            |
| crash before managed write; baseline confirmed      | `interrupted_before_write`; no replay                                                 |
| crash after write; target confirmed                 | warning `recovered_target_reached`; no replay                                         |
| writer fails and writer-owned rollback is confirmed | failed + `writer_failed_baseline_restored`; `managed_write=compensated`               |
| target/readback mixed or unavailable                | `recovery_required`; partial result lists unverified/remaining work                   |
| observer receives `{jobId,eventSeq}`                | the matching SQLite snapshot/event sequence is already committed                      |

## 5. Good / Base / Bad Cases

- Good: two concurrent applies race; one writes once, the other receives the
  same execution as an idempotent replay.
- Good: cancel is accepted after snapshot but before managed-write claim; the
  persisted raw row uses v20 `failed` plus `cancelled_before_write`, while the
  public DTO says `cancelled`.
- Good: a crash after target write is recovered only by real DB/device/live
  readback and becomes `recovered_target_reached` without a second write.
- Base: an old v1 running job is read as five phases with a synthetic skipped
  snapshot marker; its stored JSON remains untouched.
- Bad: add `cancelled` to the existing schema-v20 CHECK without a migration,
  retry the writer during recovery, or let renderer input select a path/script.

## 6. Tests Required

- Rust Change Plan tests assert typed descriptor exactness, plan/digest
  idempotency, concurrent duplicate writer count, stale/TTL/secret rejection,
  and existing Quick Setup/backup/takeover projection parity.
- Cancellation tests must race through the real execution gate and verify both
  pre-write acceptance/writer-zero and post-commit rejection.
- Observer tests must read SQLite inside the callback and prove every emitted
  event sequence is already committed.
- Fault-injection tests cover both descriptor fault points and assert recovery
  changes no writer call count.
- `upsert_failed_create_without_insert_restores_unchanged_baseline` proves a
  failed new-row writer is classified as baseline restored, retains original
  native bytes and does not manufacture a saved Provider. Successful upsert
  and stale credential-reference tests retain their persisted-row assertions.
- DAO tests insert legacy v1 `apply/reconcile` JSON/events directly and prove
  public normalization without rewriting the raw row.
- Shared `tests/fixtures/changePlanDtoContract.v2.json` must match Rust serde
  and pass the renderer strict parser for plan/job/cancel/event-hint fields.
  Its `v2` suffix names the wire protocol, not a second frontend generation.
- Renderer tests cover idempotent replay, cancel DTO validation, five-phase labels,
  compensated state, cancelled/interrupted/recovered result copy, and browser
  native-only behavior.
- Run `mise run rust:fmt:check`, `mise run rust:clippy`, `mise run rust:test`,
  `mise run typecheck`, `mise run test:unit`, browser tests, repository
  contracts, then the full prearchive gate.

## 7. Wrong vs Correct

Wrong:

```text
retry apply after timeout -> call Provider writer again
cancelled -> write status='cancelled' into schema v20
event -> emit full mutable job before SQLite commit
```

Correct:

```text
same plan/digest -> return the existing execution, writer +0
cancelled -> persist v20-legal failed + cancelled_before_write -> project cancelled
transition -> commit snapshot + event -> emit only {jobId,eventSeq}
recovery -> inspect real authorities -> classify -> never replay writer
```
