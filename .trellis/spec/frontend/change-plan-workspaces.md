# Renderer Change Plan Workspace Contract

## 1. Scope / Trigger

Read this contract before changing Renderer Change Plan preview/apply presentation,
Codex or WorkBuddy save workspaces, saved Codex source switching, automatic
Change Job observation, cache/cancellation lifetime, or terminal readback.

Primary Renderer owners are:

- `src/shared/features/change-plans-ui/ApplyWorkspace.tsx`,
  `ChangePlanWorkspace.tsx`, `ChangePlanReceipts.tsx`, `useChangeJob.ts`,
  `changePlanErrors.ts`, and
  `view-model.ts` for shared presentation, source switching, job observation,
  error projection, and evidence-correct status;
- `src/pages/models/apply/SavePlanWorkspace.tsx` plus the Codex/WorkBuddy
  wrappers for Models-specific save admission;
- `src/pages/auth/CodexRequestSource.tsx` for the sole saved Codex
  Provider-switch entry;
- `src/shared/features/change-plans.ts` and `queries.ts` for strict DTO/Port
  contracts and Query keys.

Native plan creation, typed execution, idempotency, compensation, persistence,
and crash recovery belong to
[Change Plan Typed Executor](../backend/change-plan-executor.md). Model drafts,
validation, and product-specific readbacks remain in
[Renderer Models](./models.md); account/connection ownership remains in
[Renderer Managed Accounts](./managed-auth.md).

## 2. Signatures

Apply presentation accepts only the opaque plan identity:

```ts
type ConfirmChangePlanInput = {
  readonly planId: string;
  readonly planDigest: string;
};
```

The manual GUI read is independent of the live observer.

```text
ChangePlansPort.readChangePlanReceipts(input: ChangePlanReceiptQuery)
  -> Promise<ChangePlanReceiptPage>
read_change_plan_receipts({ input: { operation, planId?, beforePlanId? } })
  -> { items: Array<{ operation, targetProviderName, job }>, nextBeforePlanId: string | null }
```

The shared job observer is:

```text
useChangeJob(port: ChangePlansPort, active: boolean)
  -> {
       job: ChangeJobSnapshot | null,
       error: { code: ChangePlanErrorCode } | null,
       setJob(snapshot: ChangeJobSnapshot | null),
       refetch()
     }

featureKeys.changeJobs
  = ["fyagent", "change-plans", "job"]
featureKeys.changeJob(jobId)
  = ["fyagent", "change-plans", "job", jobId]
```

`SavePlanWorkspace<Request>` receives a typed request/create callback and
product copy from the Codex or WorkBuddy wrapper; that request may contain an
API key and therefore remains mounted/imperative state. `ChangePlanWorkspace`
receives only parsed Provider summaries/current ID and an optional terminal
readback callback. Shared apply/source-switch surfaces accept no native path,
command, credential, arbitrary operation body, or caller-defined Query key,
and `SavePlanWorkspace` never forwards its request to apply.

## 3. Contracts

### Default silent snapshots and focused confirmation

Model configuration saves retain atomic local snapshots
(`~/.fyagent/change-snapshots`), a 10-second Undo Toast for eligible changes
(`notifyUndoableChange`), and the TopBar Change
History timeline (`#464`). Single low-risk Skill/MCP switches apply directly
through ordinary save without an Undo Toast, while bulk Skill/MCP assignments
use explicit preview-then-confirm (`预览所选 -> 确认执行` or matrix draft apply)
and record an atomic batch snapshot with undo support.

Codex and WorkBuddy plan creation opens a single confirmation workspace,
including plans with only notices, informational risks, or no warnings.
Show the affected software, permission changes and billing source before
enabling explicit confirmation. WorkBuddy subscription consent authorizes
selection only. It never submits the model configuration. Keep the submitted
draft on close. Preview and cancellation must make zero configuration writes.
Use the same workspace for progress and recovery, and keep saved Codex source
switching in Auth.

When a confirmation workspace is shown before admission, display the concise
operation summary, deduplicated native write scope, and actionable warnings.
Read scope, credential capability, and preview expiry remain in a
keyboard-accessible closed details disclosure. Never translate opaque provider
codes into invented values.

After admission, show the job progress and readback result; do not ask the user
to regenerate a consumed plan while its job is running. When post-admission
readback or settlement fails, surface a one-click read-only check/retry action;
when saved-source apply throws before admission is known (`admissionUnknown`),
keep subsequent writes locked. Provide an exact read for that plan, then
direct the user to reopen FyAgent and inspect current configuration.

### File-impact disclosure

`ApplyWorkspace` accepts native-owned `writeTargets` and composes the shared
`FileWriteDisclosure`. Saved-source selection freezes that source's targets
with the generated plan, so a later selection/readback does not relabel the
operation. Missing targets cannot become permission to apply a source switch.
Root Quick Setup and per-source target lists have distinct ownership: sources
with generated model catalogs disclose those files too. Paths are display-only;
apply still sends only the existing opaque plan identity/digest.

### Ownership and route boundaries

- Models owns adding, editing, testing, and saving configurations. Saving still
  activates the submitted configuration; labels must not imply a draft-only
  native operation that does not exist.
- Auth software-connections detail owns switching among already-saved Codex
  Providers. Models links to that closed destination and must not mount a
  second `ChangePlanWorkspace`.
- `ApplyWorkspace` is presentation over parsed plan/job state. It derives copy
  from the shared view model, uses `useId` for mounted-instance-safe labels,
  and never becomes model/account authority.
- Codex and WorkBuddy wrappers adapt typed creation and copy to one
  `SavePlanWorkspace`; they do not clone apply, polling, or error state.

### Write admission and secret lifetime

- Preview creation and apply are separate. Apply sends exactly
  `{planId, planDigest}` from the parsed preview; the Renderer never resends the
  write set, Provider document, path, overwrite token, or credential.
- API-key-bearing save requests stay in the mounted Models draft and imperative
  call stack. Do not place them in `useMutation` variables, Query keys/data,
  URL state, storage, analytics, or a second persistent workflow store. Follow
  [Renderer and Build Input Security](./security-boundaries.md).
- `ApplyWorkspace` and each owning controller use synchronous refs in addition
  to rendered disabled state, so two same-tick activations admit one operation.
- Closing or unmounting invalidates late UI replies. The native job may
  continue. A detached receipt or lost reply can still reach the owning
  write guard via `onUnobservedApply` without sending the draft or reviving
  the closed preview. Unknown admission must never trigger a write retry.
- Saved-source switching treats an apply exception before admission can be
  classified (`admissionUnknown`) as unknown authority. It locks later
  source/account writes and offers `查看本次结果` followed by a separate
  configuration check. A receipt cannot unlock a pending change or retry it.
- An immediate `getChangeJob` after successful admission is part of the
  explicit busy operation. It is not a second polling scheduler.

### Query-owned job observation

- Only `jobId` is component state. Strictly parsed, redacted
  `ChangeJobSnapshot` values live in TanStack Query; raw native diagnostics and
  write requests never enter Query or Mutation caches.
- Automatic reads require both the caller's `active` flag and inherited
  `PersistentSurface` visibility. Hiding a visited route pauses observation but
  does not stop the backend job.
- A `planned` or `running` job refetches every 1,000 ms through Query's
  single-flight lifecycle. Retry, focus refetch, and reconnect refetch are
  disabled. Terminal state or a sanitized read error stops the interval while
  retaining the last authoritative snapshot.
- A lower native `revision` cannot replace a newer cached snapshot, whether it
  arrives from a late read or an older seed.
- The query consumes Query's AbortSignal after IPC resolves. IPC itself is not
  abortable; canceled/hidden observers reject late acceptance with Query's
  `CancelledError`. Use `signal.aborted`, not
  `AbortSignal.throwIfAborted`, so minimum native WebViews need no newer API.
- Hiding or clearing one observer cancels only an inactive query. A second
  visible observer of the same job keeps the shared read alive.
- Set one `featureKeys.changeJobs` family default with `gcTime: 0` before the
  first `setQueryData` seed, and use the same observer lifetime. When the final
  observer leaves, the job cache is eligible for immediate collection. Do not
  add per-job defaults, custom eviction timers, `setInterval`, or a parallel
  promise cache.

### Reading accepted GUI operations

- The sole saved-source history lives in Auth. The Codex save view includes
  header approvals. WorkBuddy has independent model and subscription histories.
  Opening the records never reads an account, requests a credential, runs a
  probe, enables a feature, or sends a configuration write. Workbench palette
  imports retain their own project-scoped lookup.
- An explicit click requests exactly one operation family. No ID requests the
  first page. `beforePlanId` requests older records. At most ten rows are valid.
  A non-null next cursor equals the last plan ID of a full page. `planId`
  requests only that operation's plan and yields zero or one row with a null
  cursor. These optional fields are mutually exclusive. Reject extra fields,
  malformed opaque IDs, repeated plans/jobs, mixed families (including
  remaining effects from a different operation) and invalid cursors.
- Every selected row is re-read by its plan ID. Compare plan, idempotency key,
  target, job/execution identity when known, and ordered resources. Reject an
  older revision or event sequence. Drop late values on dismissal, hiding,
  selection or operation change. Recoverable-job discovery cannot identify
  which submission lost its response. Completed records must be discoverable
  even if the recoverable list is empty.
- Use native acceptance time, a sanitized target and closed result labels.
  Never display internal IDs, request headers, raw diagnostics or private URL
  components. For `recovered_target_reached`, evidence confirms local settings
  only. Direct the user to check the target application.
- Keep reads independent of automatic job observation and product callbacks.
  No read calls apply, cancels a job, commits a draft, offers undo, changes
  consent, settles a write guard or replaces a pending confirmation. A lost
  response focuses the result heading on the save surface. Tab reaches the
  exact read. Escape closes the record dialog and restores its trigger.

### Terminal reconciliation and recovery

- Product owners reconcile terminal jobs against their authoritative resources
  before committing a draft, while ordinary ready saves return an undoable
  `snapshotId` immediately on completion.
- Auth rereads both Codex Provider summary and managed-auth overview. Either
  failure retains the current state and exposes a one-click read-only refresh/retry
  action; retrying reconciliation must not rewrite the plan.
- Models callbacks perform the readbacks required by the owning Codex or
  WorkBuddy contract. Abnormal or unconfirmed states provide an explicit
  refresh/retry recovery path instead of permanently locking out subsequent
  user actions.
- The admitted job remains visible even when readback changes `currentId`.
  Mounted workspaces suppress duplicate delivery of the same observed terminal
  identity; a later higher native revision may require reconciliation again.
- Recoverable-job discovery may show bounded guidance with a refresh action; it
  never automatically resumes or repeats a configuration write.

## 4. Validation & Error Matrix

| Condition                                                                                                                      | Required result                                                                                                                   |
| ------------------------------------------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------- |
| Apply receives anything beyond parsed `planId + planDigest`                                                                    | Reject the design; native paths, secrets, commands, and write bodies stay out of Renderer apply.                                  |
| Confirm is activated twice before React commits disabled state                                                                 | Admit one operation through the synchronous plan/controller lock.                                                                 |
| Workspace is hidden or inactive                                                                                                | Pause automatic reads; keep the native job and last parsed snapshot.                                                              |
| A slow automatic read exceeds 1,000 ms                                                                                         | Share the in-flight Query request; do not overlap interval reads.                                                                 |
| One of several observers closes                                                                                                | Preserve a read still owned by another visible observer.                                                                          |
| Canceled observer's IPC result arrives late                                                                                    | Reject acceptance with `CancelledError`; do not overwrite current authority.                                                      |
| Snapshot revision is lower than cached authority                                                                               | Retain the newer snapshot.                                                                                                        |
| Job read fails                                                                                                                 | Cache only a closed error code, retain the last snapshot, and stop automatic polling.                                             |
| Final observer leaves                                                                                                          | Cancel obsolete acceptance and make the zero-retention job query collectible.                                                     |
| Saved-source apply admission is unknown                                                                                        | Keep the write guard, offer the exact read and advise inspecting current configuration. Never retry the write.                    |
| Exact operation absent, mismatched, stale or unreadable                                                                        | Show uncertainty with a read-only refresh. Never substitute the first or most recent item.                                        |
| Terminal owner readback fails                                                                                                  | Keep the operation visible and offer a one-click read-only reconciliation retry (`重新检查`) rather than an inescapable dead end. |
| A raw diagnostic, credential or executable write request escapes its owning draft into a cache, route, ordinary display or log | Security regression; parsed native `writeTargets` remain explicitly allowed display metadata, never apply authority.              |

## 5. Good / Base / Bad Cases

- **Good:** Models displays the parsed preview in `SavePlanWorkspace`, sends
  `{planId, planDigest}` once on confirmation, observes the job through
  `useChangeJob`, and commits state only after owner readback.
- **Good:** Auth switches a saved Codex source, keeps the admitted job visible
  after `currentId` changes, then rereads both Provider and account authority.
- **Base:** a persistent route is hidden while a native job continues. Query
  observation pauses, then resumes from the same opaque job ID when visible.
- **Base:** recoverable jobs exist. The UI warns and rereads; it does not infer
  that replay is safe.
- **Bad:** put a secret-bearing request in `useMutation`, clone an async
  `setInterval`, let Models mount a second source switcher, retry an unknown
  admission automatically, or paint success from apply admission alone.

## 6. Tests Required

```bash
mise run lint
mise run typecheck
mise run test:unit
mise run test:browser
mise run build:renderer
```

Required assertion owners:

- `tests/renderer/platform/changePlanReceiptsPort.test.ts` covers narrow IPC
  and rejected page/query shapes. `tests/renderer/pages/models/apply/ChangePlanReceipts.test.tsx`
  covers lost responses, remount with a newer operation, bounded navigation,
  redaction, late replies, keyboard return and zero business callbacks.

- `tests/renderer/pages/models/apply/useChangeJob.test.tsx`: slow-read single flight,
  terminal/error stop, hidden cancellation/resume, concurrent observers,
  revision ordering, stale reply rejection, sanitized cache, and collection;
- `tests/renderer/pages/models/apply/architecture.test.ts`: one save controller,
  Query-owned automatic reads, Auth-only source switching, and no local timer
  or Mutation-cache orchestration;
- `tests/renderer/pages/models/apply/ApplyWorkspace.test.tsx`,
  `ChangePlanWorkspace.test.tsx`, `CodexSavePlanWorkspace.test.tsx`, and
  `WorkBuddySavePlanWorkspace.test.tsx`: preview/apply identity, duplicate
  admission, unique mounted IDs, terminal delivery, close/unmount, and product
  adapters;
- `tests/renderer/pages/auth/CodexRequestSource.test.tsx`: one apply, both readbacks,
  failure/retry without rewrite, unknown admission, hidden reads, and closed
  return context;
- `tests/renderer/pages/models/Page.test.tsx` and
  `tests/renderer/pages/auth/Page.test.tsx`: owner placement, reverse invalidation,
  write blocking, and authoritative feature readback.

Renderer/browser tests do not prove native file writes, compensation, consumer
pickup, or crash recovery; those remain in the backend executor/writer tests.

## 7. Wrong vs Correct

Wrong:

```ts
useMutation({ mutationFn: () => applyChangePlan({ ...plan, apiKey }) });
setInterval(() => getChangeJob(jobId), 1_000);
```

Correct:

```ts
apiKeyRef.current = apiKey; // Mounted feature draft only.
await ports.changePlans.applyChangePlan({
  planId: plan.planId,
  planDigest: plan.planDigest,
});

// Shared Query lifecycle owns redacted job observation.
const { job, error, setJob, refetch } = useChangeJob(ports.changePlans, active);
```
