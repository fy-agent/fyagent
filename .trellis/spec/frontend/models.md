# Renderer Model Configuration Contract

## 1. Scope / Trigger

Read this contract before changing the Renderer Models route, target selection,
provider quick setup, model discovery/probing, write confirmation, Codex or
WorkBuddy Change Plans, OpenCode revisioned writes, TRAE observation, or model
credential handling.

### Upstream aggregation mode

`ProviderModesPanel.tsx` and `aggregationModels.ts` expose the upstream
Claude/Codex direct, route and stack flows on the existing Models page.
Browsing a tab does not change the active mode. `ProvidersPort` and
`providerAggregation.ts` use the existing Provider CRUD and mode/stack commands;
new providers use `addToLive: false`. The existing quick-setup form remains in
the direct tab with its existing save semantics.

Reuse the upstream DTOs, model normalization, default-provider rules and
metadata fill behavior. Codex official accounts can be the default route only;
Claude official accounts use direct mode. Stack does not fail over. Mutations
refresh mode, members and provider queries; Codex daemon restart retains its
interruption confirmation. The focused `ProviderModesPanel`, aggregation model
and port tests plus `tests/browser/aggregation.spec.ts` cover this flow.

Primary owners are:

- `src/pages/models/Page.tsx` and `OpenCodeModelsPanel.tsx` for current
  product-specific page behavior;
- `src/pages/models/QoderModelsPanel.tsx` and `TraeModelsPanel.tsx` for the
  unsupported/read-only targets;
- `src/pages/models/quickSetup.ts` and `workBuddyModels.ts` for validation
  and draft shaping;
- `src/pages/models/apply/**` for Models-specific Codex/WorkBuddy save
  adapters over the shared Change Plan workspace;
- `src/shared/features/models.ts`, `change-plans.ts`, and `ports.ts` for the
  DTOs and five actual Port owners;
- `src/shared/platform/tauri/feature-ports/models.ts`, `changePlans.ts`, and
  `qoderTrae.ts` for the desktop IPC boundaries.

Native ownership remains split by operation:

- [Codex Provider Configuration](../backend/codex-provider-configuration.md)
  owns Codex provider/auth projection and readback;
- [WorkBuddy Configuration](../backend/workbuddy-configuration.md) owns
  WorkBuddy revisioned model writes;
- [External Agent Model Integration](../backend/external-agent-models.md) owns
  TRAE observation/preflight and OpenCode model persistence;
- [Change Plan Typed Executor](../backend/change-plan-executor.md) owns Codex
  and WorkBuddy preview/apply/recovery semantics.

Shared Renderer preview/apply presentation, job observation, admission, cache,
and cross-route source-switch ownership are defined by
[Renderer Change Plan Workspaces](./change-plan-workspaces.md).

There is no aggregate `ModelPorts` or `ChangePlanPorts` type. New code uses the
focused Ports already present in `FeaturePorts`.

## 2. Signatures

### Closed route targets

`MODEL_TARGETS` is derived from `MODEL_DIRECTORY_IDS` and has this exact order:

```text
qoderwork | trae | workbuddy | grokbuild | codex | claude | opencode
```

The `target` search parameter accepts only those values. The persistent route
keeps the last valid visible target; absent/invalid input defaults to
`claude` (Claude Code). An explicit last visible target, including QoderWork,
stays selected.

### Actual Port surface

```ts
interface ProvidersPort {
  previewClaudeQuickSetup(
    request: ProviderQuickSetupRequest,
  ): Promise<ClaudeQuickSetupPreview>;
  applyClaudeQuickSetupPreview(
    request: ClaudeQuickSetupApplyRequest,
  ): Promise<ClaudeQuickSetupOutcome>;
  getSummary(
    app: "claude" | "codex" | "grokbuild",
  ): Promise<ProviderSummaryQueryData>;
  getProxyRestorePreview(
    app: ProviderAppId,
  ): Promise<ProviderProxyRestorePreview>;
  restoreManagedProxy(app: ProviderAppId): Promise<void>;
  applyQuickSetupWithResult(
    request: ProviderQuickSetupRequest,
    app: "claude" | "codex" | "grokbuild",
  ): Promise<ProviderMutationResult<ProviderSwitchResult>>;
  fetchModels(baseUrl: string, apiKey: string): Promise<FetchedModelRef[]>;
  checkReachability(baseUrl: string): Promise<ReachabilityResult>;
  checkModel(request: ModelProbeRequest): Promise<ModelProbeResult>;
  getModelProbeStatus(requestId: string): Promise<ModelProbeSnapshot>;
  cancelModelProbe(requestId: string): Promise<ModelProbeSnapshot>;
  bindXaiManaged(request: BindXaiManagedRequest): Promise<BindXaiManagedResult>;
  bindManagedProxy(
    request: BindManagedProxyRequest,
  ): Promise<BindManagedProxyResult>;
  fetchXaiManagedModels(accountId: string): Promise<WorkBuddyFetchModelsResult>;
}

interface WorkBuddyPort {
  getStatus(): Promise<WorkBuddyStatus>;
  getModelIds(): Promise<WorkBuddyModelIdsResult>;
  fetchModels(
    request: WorkBuddyFetchModelsRequest,
  ): Promise<WorkBuddyFetchModelsResult>;
  saveModels(
    request: WorkBuddySaveModelsRequest,
  ): Promise<WorkBuddySaveModelsResult>;
  checkReachability(baseUrl: string): Promise<ReachabilityResult>;
  checkModel(request: ModelProbeRequest): Promise<ModelProbeResult>;
  getModelProbeStatus(requestId: string): Promise<ModelProbeSnapshot>;
  cancelModelProbe(requestId: string): Promise<ModelProbeSnapshot>;
}

interface OpenCodeModelsPort {
  restoreManagedProxy(): Promise<void>;
  bindManagedProxy(
    request: BindOpenCodeManagedRequest,
  ): Promise<BindOpenCodeManagedResult>;
  getSnapshot(): Promise<OpenCodeModelSnapshot>;
  fetchProviderModels(
    request: OpenCodeFetchModelsRequest,
  ): Promise<FetchedModelList>;
  saveModels(
    request: OpenCodeSaveModelsRequest,
  ): Promise<OpenCodeSaveModelsResult>;
  checkReachability(baseUrl: string): Promise<ReachabilityResult>;
  checkModel(request: ModelProbeRequest): Promise<ModelProbeResult>;
  getModelProbeStatus(requestId: string): Promise<ModelProbeSnapshot>;
  cancelModelProbe(requestId: string): Promise<ModelProbeSnapshot>;
}

interface TraeWorkPort {
  validateModelConfig(
    request: TraeWorkModelRequest,
  ): Promise<TraeModelValidationResult>;
  testModelEndpoint(
    requestId: string,
    request: TraeWorkModelRequest,
  ): Promise<TraeModelProbeResult>;
  cancelModelEndpoint(requestId: string): Promise<CancelTraeModelProbeResult>;
  getModelIds(): Promise<TraeWorkModelIdsResult>;
}

interface ChangePlansPort {
  createCodexProviderSwitchPlan(targetProviderId: string): Promise<ChangePlan>;
  createCodexProviderUpsertPlan(
    request: ProviderQuickSetupRequest,
  ): Promise<ChangePlan>;
  createWorkBuddySavePlan(
    request: WorkBuddySaveModelsRequest,
  ): Promise<ChangePlan>;
  applyChangePlan(input: {
    planId: string;
    planDigest: string;
  }): Promise<ApplyChangePlanOutcome>;
  cancelChangeJob(jobId: string): Promise<CancelChangeJobOutcome>;
  getChangeJob(jobId: string): Promise<ChangeJobSnapshot>;
  listRecoverableChangeJobs(): Promise<ChangeJobSnapshot[]>;
}
```

The current `/models` page uses only `traeWork.getModelIds()`. TRAE validation,
probe, and cancellation are real shared/native capabilities, but this route
does not currently expose them as model-management controls.

### Model probe lifecycle DTOs

`ModelProbeRequest` adds a required lowercase canonical RFC4122 UUID v4
`requestId` to the existing app, URL, credential, model and protocol request.
The three focused model Ports share the following public read-only lifecycle:

```ts
interface ModelProbeSnapshot {
  requestId: string;
  phase: "running" | "retrying" | "cancelling" | "completed" | "cancelled";
  requestCount: number;
  retryCount: number;
}
```

`ModelProbeResult` retains its prior status/message/latency/model fields and
requires `requestId: string | null`, `terminal: "completed" | "cancelled"`,
`requestCount`, `retryCount` and `inputMode: "compatibility"`. Registered desktop
commands always return the matching non-null ID; null is only an internal
unregistered service result. The native adapter rejects missing/mismatched IDs,
unknown members, invalid count combinations and success with a cancelled terminal.
Request counts are integers 0–2, retry count is `max(0, requestCount - 1)`;
`running` cannot report 2, and `retrying` reports 2. Identity-only native commands
are `stream_check_model_status` and `stream_check_model_cancel`; snapshots carry
no credential, URL or model body.

### Core write DTOs

Provider quick setup is:

```ts
interface ProviderQuickSetupRequest {
  name: string;
  baseUrl: string;
  apiKey: string;
  modelId: string;
  protocol?: "anthropic" | "responses" | "chat";
  codexFeatures?: { imageExtension?: boolean; websockets?: boolean };
}
```

Claude uses the private `claude-quick-setup.ts` v1 contract. Preview returns a
canonical UUID v4, up to two actual write targets and preserved paths. Apply
accepts only `{previewId}`. The old
request-bearing `applyQuickSetupWithResult` keeps its compatible signature but
rejects Claude before invoke; the native legacy command also rejects it before
business writes. Codex and Grok Build retain their existing protocols.

The parsed Claude outcome separates `providerState` from the two file results
(`claude_settings`, `claude_mcp`). Its closed overall state is `applied`,
`partial`, `stale`, `rolledBack` or `unknown`. A file's `rolledBack` means its
attempted write failed with the exact preimage retained or restored;
`notAttempted` means the atomic writer was never called. Neither state means
the Provider row or the entire save was undone.

WorkBuddy/OpenCode writes include the current authoritative revision and may
return one of:

```text
saved
overwrite_confirmation_required { token, existingIds }
concurrent_modification
```

Change Plan apply accepts only `{planId, planDigest}` from a previously parsed
plan. The UI never re-sends the preview's write set or credential material as
an apply instruction.

## 3. Contracts

### Routing, persistence, and query ownership

- The route selector order comes from the shared product directory. A page must
  not maintain a competing target list or introduce Gemini/Hermes merely
  because native provider code supports other products elsewhere.
- `usePersistentSearchParams` and `useStickyVisibleValue` own the visible
  target. Hidden persistent trees must not rewrite the Models query string.
- Provider, WorkBuddy, TRAE, and OpenCode observations have separate query keys
  and are enabled only when their panel is active. A cached result from one
  target is never projected into another target's UI.
- QoderWork renders the current explicit product statement that third-party
  model configuration is unsupported. It exposes no fetch, probe, save, path,
  or external-settings action.
- TRAE renders only `getModelIds()` observation and guidance that FyAgent does
  not write the local cache. It exposes no fetch/save action in this route.

### Claude, Grok Build, and Codex provider flows

- Models, Auth and Change Plan previews share the `FileWriteDisclosure`
  feature control, not a Models-page component or duplicated markup/parser.
  Paths and backup paths are native-owned display metadata. The root Provider
  summary has Quick Setup targets; individual saved sources additionally carry
  their own `writeTargets` (including a generated Codex catalog when relevant).

- `ProviderPanel` is shared only by `claude`, `grokbuild`, and `codex`. It owns
  local `name`, `baseUrl`, API key, `modelId`, fetched model IDs, connectivity
  tests, write confirmation, and per-target warning state.
- Fetching models calls `providers.fetchModels(baseUrl, apiKey)` and keeps the
  API key in the current draft so the same credential can be used for probe or
  save. Fetch success is not a persisted configuration.
- Claude obtains its actual confirmation scope from
  `previewClaudeQuickSetup`, including preserved paths. Grok Build uses the
  native summary targets. React never constructs target or backup paths. Codex and
  WorkBuddy disclose those targets in the single Change Plan preview, without
  an earlier write-confirmation dialog. Closing that preview preserves the form
  draft and does not apply or save it.
- Claude confirms only the retained preview identity through
  `applyClaudeQuickSetupPreview`. Editing, changing target, hiding or unmounting
  the panel invalidates a late preview. Stale preserves the draft/key and
  requires a fresh preview; one confirmation cannot apply twice.
- Claude renders each file's parsed outcome independently. A Provider/current
  readback cannot upgrade partial/unknown into success. Unknown/partial or an
  unclassified apply failure blocks further Claude writes in the parent page,
  including results arriving after the child panel was unmounted by a target
  switch. Release the temporary write lock in `finally`, including a failed readback.
- Grok Build calls `applyQuickSetupWithResult`, then rereads `getSummary`. It
  claims the new provider is current only when the reread `currentId` equals
  the closed quick-setup provider ID.
- `APPLY_FAILED_ROLLED_BACK` is the only direct-provider error currently treated
  as confirmed baseline restoration. An unclassified failure or
  `ROLLBACK_PARTIAL_STATE_UNKNOWN` blocks further writes for that target until
  the owning `/models` page is unmounted/remounted and authority can be reread.
  `blockedProviderWrites` lives on `ModelsPage`; switching targets or merely
  remounting a child Provider panel does not clear the block. An explicit
  subscription exit may clear only its own target after the complete recovery
  readback specified in [Managed Account Subscriptions](./managed-account-subscriptions.md).
- Codex does not call the legacy direct apply path. It creates a parsed Change
  Plan through `createCodexProviderUpsertPlan`; when the plan is `ready` without
  elevated risk (`!hasElevatedPlanRisk(plan)`), it applies only `{planId, planDigest}`
  immediately and emits the 10-second Undo Toast on completion, surfacing
  `SavePlanWorkspace` when the admitted job is still queued/running (`planned` /
  `running`), when the plan carries elevated risk requiring pre-apply review, or
  when preview/apply enters a recovery state.
- Codex image-extension and WebSocket choices exist only in the Codex request.
  The page sanitizes returned warning codes against the closed
  `CodexProviderMutationWarning` union.

### Saved sources and actual target configuration

- `ProviderSummaryQueryData.live` is an independent native file observation:
  `{ target, state, exists, connection }`. Native always returns it. The optional
  TypeScript member preserves older host/mock compatibility; absence means
  unknown and the Tauri adapter normalizes it to `unreadable`, never `missing`.
- States are `configured`, `not_configured`, `missing`, and `unreadable`.
  `configured` requires an existing file and at least one safe model/endpoint;
  its connection has exactly `baseUrl`, `modelId`, and `protocol`, each nullable
  when unspecified. `not_configured` means the file is present without an
  explicit usable model/endpoint. `missing` requires known absence; unreadable
  existence may be `true`, `false`, or `null` when metadata is unknown.
- DB `currentId` and saved `connection` are not evidence of actual target state.
  The actual file may have been changed outside FyAgent. Keep/replace UI uses
  the independent observation and does not infer successful authentication,
  connectivity, CLI overrides, or process runtime configuration from it.
- Malformed/secret-bearing/wrong-target live wire fields produce a neutral
  `unreadable` observation while retaining an independently valid saved list.
  The root and saved-source allowlists still fail closed. Target metadata
  failure also marks live unreadable rather than silently making an empty
  `writeTargets` list look like a ready save target.

### Shared API protocols and production presets

- `domain/configuration/providerApi.ts` owns the closed protocol and production
  preset matrix. `ProviderApiFields` fills the actual shared ProviderPanel;
  retired provider snapshots are not a second preset authority for this flow.
- Claude accepts Anthropic Messages, Codex Responses or Chat, and Grok Build
  Responses. Omitted request protocol preserves the previous target default.
  Explicit protocol travels through validation, the Quick Setup DTO, the
  Change Plan port, native derivation, public readback and model probes.
- Alibaba pay-as-you-go/Coding Plan and Ark general API/Coding Plan remain
  separate options with distinct endpoint/key-scope/use copy. Tencent means
  TokenHub Hy3 with a Hy3-scoped API key, not Cloud SecretId/SecretKey or a
  Coding/Token Plan key. Account-specific model IDs remain editable.
- Selecting a preset or explicitly filling a saved source changes only local
  form fields and clears both the Key state and its ref. Blank Key is rejected
  even if the fixed Quick Setup row exists: a source/product change must never
  become implicit reuse of that row's credential. No fetch, probe or write runs
  on selection. A failed preview preserves the public draft fields.
- Public Provider summaries may carry exactly `connection: {baseUrl, modelId,
protocol}`. Unsupported shapes omit that projection. Keys/references/private
  settings are never returned to refill a form. The selected saved source is
  copied into this page's existing Quick Setup form; this does not retarget the
  existing native writer to arbitrary provider IDs.
- Chat remains a valid persisted protocol. The UI states that modern Codex
  direct clients may require a compatible client or existing conversion setup;
  choosing Chat does not turn on a proxy. Responses-only image/WebSocket
  controls are disabled and cleared for Chat.
- Known tool-restricted plan endpoints and dedicated `sk-sp-` credentials cannot
  use generic model discovery/probes. Renderer and native both enforce this;
  the page directs users to their permitted target tool. Other probes remain
  user initiated and use the selected protocol. Success does not prove the
  target client reloaded the saved configuration.

### Existing account subscription to a local Agent

[Managed Account Subscriptions](./managed-account-subscriptions.md) owns the explicit
account/model picker, binding DTOs, target-local failure/readback rules and
subscription regression matrix. Read it when changing `bindManagedProxy`, `bindXaiManaged`,
`fetchXaiManagedModels` or `XaiSubscriptionSection`. It extends this Models
contract rather than duplicating authentication or Change Plan ownership.
Claude Code/Grok Build apply only after confirmation and authoritative rereads; Codex
binding remains a draft before the existing Auth source-plan flow. WorkBuddy
keeps its API-key workflow, and a saved source is not live entitlement evidence.

### WorkBuddy flow

- WorkBuddy reads `getStatus()` and `getModelIds()` separately. A read is
  authoritative only when both queries succeed; refreshing one cannot confirm
  the other.
- Model fetch accepts `allowNoApiKey`, keeps the submitted key in the draft,
  rejects a returned model ID containing that key, and records whether the
  native list was truncated.
- Draft IDs preserve order and uniqueness; fetched and manual IDs are split in
  the write request. A model ID containing the submitted API key is rejected
  before save.
- Normal save captures the current draft revision and native expected revision,
  creates a WorkBuddy Change Plan, and applies `{planId, planDigest}` directly
  through `ChangePlansPort` when ready without elevated risk (emitting the
  10-second Undo Toast on completion), surfacing `SavePlanWorkspace` when the
  admitted job is queued/running (`planned` / `running`), when elevated risk
  requires pre-apply review, or when preview/apply enters recovery. A stale plan
  is regenerated rather than retried with an old digest.
- Terminal Change Plan handling rereads both WorkBuddy queries. An unconfirmed
  job keeps writes blocked; success/warning commits the captured draft revision
  only when the job is not an unconfirmed authority state.
- Deleting an existing model is a distinct confirmed action that calls
  `workbuddy.saveModels` directly with `removedModelIds`. If that direct call
  returns an overwrite token, the already confirmed delete may resubmit once
  with the token; this is not the normal add/save flow.

### Change Plan workspace lifecycle

Models owns editing/adding/testing and saving a configuration. Saving still
activates the submitted configuration and its button/copy must say so; this
contract does not invent a draft-only native API. Codex and WorkBuddy wrappers
supply typed request/create callbacks and product copy to one
`SavePlanWorkspace`; product-specific terminal callbacks still perform the
readbacks defined above before committing draft state.

Switching an already-saved Codex source lives only in Auth's
software-connections detail. Models links there with
`consumer=codex&view=connections`, preserves the validated Agent return tuple,
and must not mount a second switch workspace. See
[Managed Accounts](./managed-auth.md#saved-codex-request-source).

The shared identity-only apply contract, same-tick admission, secret-bearing
request boundary, Query-owned observation, revision ordering, cancellation,
zero-retention cache, and terminal delivery rules live in
[Renderer Change Plan Workspaces](./change-plan-workspaces.md). Keep this heading
as the compatibility anchor for archived references; do not duplicate that
shared lifecycle here.

### OpenCode flow

- OpenCode reads a strict `OpenCodeModelSnapshot` containing providers,
  revision, path/backupPath, and existence. The UI selects an editable provider
  by its exact provider ID and keeps builtin-provider structure intact. Managed
  subscription providers are excluded from ordinary API-key editing and use the
  dedicated binding/restoration flow.
- Fetch uses `fetchProviderModels`, preserves the key for later save, and keeps
  ordered unique model IDs plus `ownedBy` metadata for local icons/grouping.
- Normal save includes `expectedRevision`, shows the native write target, and
  calls `saveModels`. `concurrent_modification` requires reread. An initial
  `overwrite_confirmation_required` opens an explicit overwrite confirmation;
  only its matching token may be resubmitted.
- Delete is separately confirmed and may use one native overwrite token after
  that confirmation. An expired/invalid token becomes a failed operation and
  requires reread; the UI does not manufacture success.
- Every terminal direct write performs authoritative snapshot reread when the
  operation semantics permit it. The saved result alone is not a replacement
  for current revision/path/provider state.

### Runtime parsing boundary

- `changePlans.ts` strictly validates request identity, plan/job exact keys,
  closed enums, plan digest, resource sets, and result state before UI use.
- `qoderTrae.ts` strictly validates TRAE requests/results, canonical UUID v4
  request IDs, closed reason/state combinations, and the model-ID snapshot.
- `models.ts` strictly parses provider summaries, fetched provider refs,
  reachability/model-probe results, and OpenCode snapshot/fetch/save results.
- `claude-quick-setup.ts` strictly parses the private preview, identity-only
  request and outcome before UI use. Reject extra authority, invalid identity,
  duplicate paths/targets and inconsistent result states.
- `parseModelProbeResult` validates the result shape and closed status, but it
  does not currently bind `modelUsed` back to `request.modelId`. Do not claim
  cross-request identity protection at this Port boundary; adding it requires
  an adapter regression test and a deliberate native-alias policy.
- The current adapter still forwards these responses with compile-time typing
  only: `providers.applyQuickSetupWithResult`, `workbuddy.getStatus`,
  `workbuddy.getModelIds`, `workbuddy.fetchModels`, and
  `workbuddy.saveModels`. Do not document them as runtime-validated until a
  parser is actually added at the Port boundary.
- Components do not cast arbitrary IPC values or call `invoke()` directly.

### API key and sensitive-state boundary

- API keys live in controlled input state plus a ref for the mounted panel. They
  are never placed in route/search params, query keys, local/session storage,
  analytics, visible error text, or model IDs.
- Fetch/probe intentionally retain the key for the remaining draft. A terminal
  save clears it only when the submitted draft revision is still current;
  unmount also clears the ref/state by destroying the panel.
- A base URL must be HTTP(S), have a hostname, and contain no username,
  password, query, or fragment.
- Provider Quick Setup additionally rejects the API key when it appears in the
  normalized URL host/path, configuration name, selected model ID, or reserved
  quick-setup provider ID. WorkBuddy rejects key collisions in its normalized
  URL and model IDs. OpenCode rejects fetched/selected model IDs that equal or
  contain the key, but the current renderer/native save path does not apply the
  same text-collision rule to OpenCode `providerName` or `baseUrl`; do not claim
  that broader guard exists.
- Port requests currently carry the plaintext API key to trusted native code.
  This renderer boundary is not a `SecretRef` contract and must not be described
  as one.
- Fetch/probe/write failures render closed generic copy. Native diagnostics,
  response bodies, credentials, and raw provider errors do not enter the DOM.

### Connectivity tests and preview evidence

- Reachability and model probes are separate operations. Model probe is offered
  only after candidate IDs exist and uses the selected ID plus the current
  draft revision; changing the owning draft invalidates a stale result.
- A logical model probe sends one fixed-protocol URL request, with one additional
  attempt only after an actual transport timeout. HTTP response text containing
  `timeout` or `abort` is not a retry trigger. Public counts record dispatched
  attempts: cancellation before dispatch is zero; the maximum is two.
- Before testing, the dialog explains estimated compatibility input of about
  1024 tokens, the possible second request and possible usage for each request.
  This estimate is not billed-token or cost measurement. Anthropic keeps its
  output cap; Chat/Responses keep their protocol compatibility without a universal
  output cap. Local short-input accept/reject fixtures must pass before changing
  that default; they do not prove a real upstream's minimum input or billing.
- Cancel acknowledgement displays `cancelling` and leaves the operation busy.
  Only the original matching probe result can display `cancelled`, after native
  transport disposal and terminal arbitration. A completed terminal cannot flip
  to cancelled; a failed cancellation can be retried. Previously dispatched
  upstream work may still incur usage after local cancellation.
- Operation identity admits one probe/cancel in a tick. Hidden persistent surfaces
  pause status polling without dropping the original result Promise; unmount
  requests best-effort native cancellation. Results and progress from an old draft
  revision stay out of the current draft. Native status phases/counts merge
  monotonically, and obsolete read/cancel acknowledgements cannot replace newer
  terminal or cancelling evidence. The registry is bounded to 128 identities with
  five-minute completed retention and is not persisted across native restart.
- A successful fetch/probe proves only the native request result. It does not
  prove the configuration was saved or that a vendor process reloaded it.
- `ModelsWriteConfirmDialog` is a target/path confirmation, while a Change Plan
  preview is a neutral, parsed plan. Neither is an apply result.
- Change Plan job UI derives status, compensation, recovery, live-config, and
  usage evidence only from the parsed job snapshot. It never infers provider
  use from a successful write.

## 4. Validation & Error Matrix

| Condition                                                                           | Required result                                                                                                                                                            |
| ----------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Unknown/absent route target                                                         | Use the closed default `claude`; do not mount an arbitrary panel.                                                                                                          |
| QoderWork selected                                                                  | Show unsupported guidance only; issue no model IPC.                                                                                                                        |
| TRAE selected                                                                       | Read/display model IDs only; do not expose local save controls.                                                                                                            |
| Base URL contains credentials/query/fragment or is not HTTP(S)                      | Reject before fetch, probe, plan, or write.                                                                                                                                |
| API key is empty where `allowNoApiKey` is false/absent                              | Reject before fetch, probe, plan, or write and focus the key field.                                                                                                        |
| Provider Quick Setup key collides with name/URL/model/reserved provider ID          | Reject locally before the request.                                                                                                                                         |
| WorkBuddy key collides with normalized URL or any returned/manual/selected model ID | Reject in the renderer/native owner before display or persistence.                                                                                                         |
| OpenCode key collides with a fetched/selected model ID                              | Reject in the native fetch/save owner. Do not infer an equivalent `providerName`/`baseUrl` text-collision check.                                                           |
| Fetch/probe fails                                                                   | Show generic safe failure and keep the current draft/key for correction.                                                                                                   |
| Model probe returns a structurally valid result with a different `modelUsed`        | The current adapter accepts the shape; do not present this as an implemented request-binding guard. A hardening change must define alias policy and add a regression test. |
| Direct provider reread does not confirm `currentId`                                 | Report saved/pending confirmation; do not claim current provider.                                                                                                          |
| Direct provider error is not confirmed rollback                                     | Mark authority unknown and block further writes for that target.                                                                                                           |
| Codex/WorkBuddy plan is stale                                                       | Require regenerate; never apply the old digest.                                                                                                                            |
| Change Plan is preview-only                                                         | Do not show success or mutate until `applyChangePlan` admits a job.                                                                                                        |
| Change Plan terminal state is unconfirmed                                           | Reread and keep writes blocked; do not commit the draft.                                                                                                                   |
| Automatic job read exceeds its polling interval                                     | Share the in-flight read; do not start overlapping interval requests.                                                                                                      |
| Workspace is hidden or inactive                                                     | Pause automatic reads; ignore its canceled late result without canceling the native job or another active observer.                                                        |
| Job read returns an error                                                           | Cache only a closed error code, retain the last snapshot, stop automatic polling.                                                                                          |
| A snapshot has a lower native revision                                              | Retain the newer cached authority.                                                                                                                                         |
| Save is clicked twice before React commits state                                    | Admit one write using the synchronous operation guard.                                                                                                                     |
| Last job observer is removed                                                        | Cancel acceptance of its obsolete read and collect the zero-retention query.                                                                                               |
| WorkBuddy one of status/model-ID rereads fails                                      | Treat authoritative reread as failed.                                                                                                                                      |
| Returned WorkBuddy/manual model ID contains the submitted key                       | Reject and never persist/display it as a model.                                                                                                                            |
| OpenCode/WorkBuddy revision changed                                                 | Return/show concurrent modification and reread before retry.                                                                                                               |
| Initial OpenCode overwrite is required                                              | Show explicit confirmation and reuse only the issued token.                                                                                                                |
| Overwrite token is expired/invalid                                                  | Fail, reread, and require a new confirmation.                                                                                                                              |
| Panel unmounts                                                                      | Destroy unsaved panel-local key and draft state.                                                                                                                           |
| Raw native error/body/key reaches DOM, URL, storage, or logs                        | Security regression.                                                                                                                                                       |

## 5. Good / Base / Bad Cases

- **Good:** fetch Claude model refs, select one, confirm the actual native
  preview, apply only its identity, and display independent file results before
  the authoritative Provider reread. Partial remains partial.
- **Good:** create a Codex or WorkBuddy Change Plan, render its neutral preview,
  apply only `{planId, planDigest}`, poll the parsed job, and reread authority
  before committing the draft.
- **Good:** OpenCode reports concurrent modification; keep the draft, reread the
  snapshot, and require a fresh save/overwrite decision.
- **Base:** QoderWork shows no configurable controls; TRAE displays a truncated
  or empty observed list with honest guidance.
- **Base:** a model fetch succeeds and keeps the API key so the user can probe or
  save; no persistence claim is made.
- **Bad:** introduce a fake `ModelPorts`, route every product through Change
  Plans, call TRAE write controls from this page, call WorkBuddy direct save for
  its normal add flow, retry a stale plan/token, or clear the key after fetch
  while claiming the draft is preserved.

## 6. Tests Required

Run the focused Renderer checks through the repository task runner. Required
assertion owners include:

- `tests/renderer/pages/models/Page.test.tsx`: exact target order/default,
  Qoder/TRAE non-write behavior, provider/WorkBuddy/OpenCode fetch-save-delete
  flows, key retention/clearing, write blocking, authoritative reread, partial
  rollback, truncation, warnings, target confirmation, and connectivity probes;
- `tests/renderer/pages/models/quickSetup.test.ts`: closed target parsing, URL/key
  validation, exact minimal provider request, Codex feature payload, and manual
  model ID parsing;
- `tests/renderer/pages/models/ModelConnectivityTest.test.tsx` and
  `workBuddyModels.test.ts`: draft-revision probe invalidation, search/grouping,
  ordered uniqueness, fetched/manual split, same-tick probe/cancel admission,
  cancel acknowledgement versus matching terminal, failed cancel retry, hidden
  polling, unmount, mismatched identity and late old-draft results;
- `tests/renderer/platform/modelProbePort.test.ts`: exact identity-only lifecycle
  payloads, mandatory returned counts, mismatch/impossible/expanded DTO rejection,
  cancelled-before-dispatch, all three focused Ports and native-only browser calls;
- `services::model_probe::tests`: three fixed protocol request projections,
  short-input accept/reject loopbacks, timeout-only two-attempt behavior, zero-
  dispatch cancellation, in-flight disposal, irreversible terminals, canonical RFC
  identity and credential redaction before bounded diagnostic truncation;
- `tests/renderer/platform/featurePorts.test.ts`: exact Provider, WorkBuddy, OpenCode,
  and TRAE command/payload mappings plus every runtime parser currently owned by
  the adapter. Reachability payload tests pass URL only; a future model-probe
  request/response identity check needs an explicit mismatched-`modelUsed`
  regression;
- `tests/renderer/platform/providerLiveSummaryPort.test.ts`: independent actual
  target state, old-host unknown fallback, partial explicit fields, target
  binding, closed live fields, and preserved saved-source error boundaries;
- `tests/renderer/features/change-plans.test.ts` and
  `tests/renderer/platform/changePlansPort.test.ts`: exact plan/job parsing, request
  validation, digest/ID binding, and command names;
- `tests/renderer/pages/models/apply/*.test.tsx`: neutral preview, one apply under
  repeated/StrictMode clicks, stale regeneration, Models-specific terminal
  callbacks, recovery/compensation copy, and no secret/backend diagnostics;
- `tests/renderer/app/router-shell.test.tsx`: persistent Models lifetime and hidden
  route/query isolation.

Shared observer, source-switch, Query ownership, and cross-route regressions
are listed in
[Renderer Change Plan Workspaces](./change-plan-workspaces.md#6-tests-required).

Native writer, rollback, file/readback, and real-provider behavior remain owned
by the linked backend contracts and native/HIL tests. Renderer tests do not
prove a vendor process reloaded or used a model.

## 7. Wrong vs Correct

Wrong:

```ts
const result = await ports.models.save(target, form);
setSaved(true); // No such Port; target protocols and evidence differ.
```

Correct:

```ts
if (target === "codex") {
  const plan = await ports.changePlans.createCodexProviderUpsertPlan(request);
  // Apply immediately with plan.planId + plan.planDigest when ready without elevated risk;
  // surface SavePlanWorkspace while a job is queued/running, on elevated risk, or on recovery.
} else if (target === "claude") {
  const preview = await ports.providers.previewClaudeQuickSetup(request);
  // Apply the retained preview identity directly and handle per-file outcomes.
  const result = await ports.providers.applyClaudeQuickSetupPreview({
    previewId: preview.previewId,
  });
  // Handle each file and block uncertain writes before any Provider reread.
} else if (target === "grokbuild") {
  await ports.providers.applyQuickSetupWithResult(request, target);
  const reread = await summaryQuery.refetch();
  // Claim current only when reread.data.currentId is the expected closed ID.
}
```

Credential lifetime remains owned by the API-key boundary above. Identity-only
apply, Query observation, and their wrong/correct examples live in
[Renderer Change Plan Workspaces](./change-plan-workspaces.md#7-wrong-vs-correct).

## OpenCode provider edit eligibility

`OpenCodeProviderSnapshot.editable` is a required native boolean parsed by the
model port. Missing/invalid eligibility is rejected. Existing builtin or unknown
provider shapes remain visible as model IDs with an explanation directing edits
to OpenCode. Save/delete are disabled and native writes independently reject the
unsupported shape. No npm value or private provider document reaches the panel.

The provider selector defaults to the first editable provider, while builtin/unknown
providers remain selectable for read-only inspection. Explicit creation remains
available in builtin-only configurations. Save sends the selected exact
`providerId`, or null only for explicit creation; display names do not choose
the target. Switching with a pending draft requires discard confirmation, and
cancel preserves the target, draft and transient key.

### Saved OpenCode connection refresh

`OpenCodeFetchModelsRequest` retains `baseUrl`, `apiKey`, and `allowNoApiKey`
and admits only the optional `providerId?: string | null` and
`expectedRevision?: string | null` identity fields. The native port rejects
unknown fields and malformed optional members. Existing editable selections
send their exact provider ID and snapshot revision; empty connection fields
reuse the native saved values. Creation still requires an explicit valid
connection. Public snapshots never expose saved URLs, keys or private options.
An explicit replacement address in the existing-provider form requires a new
key; probing continues to require explicit connection fields because the probe
contract does not accept saved-provider identity.

Fetch returns selectable candidates without selecting or saving them. Already
saved IDs are excluded from candidates and remain unchanged when a candidate
is deselected. Only explicit selections and manual IDs enter the save request.
Repeated fetches preserve selections; switching providers discards candidates
and accepted drafts under the existing discard confirmation. Async fetch
results require the current mounted/active target, snapshot revision and draft
revision; a changed draft cannot accept an older response. Fetch failures keep
saved IDs and selections. `OPENCODE_CONCURRENT_MODIFICATION` triggers a safe
notice and snapshot reread before retry; raw upstream/native errors are hidden.

Existing saves send their exact provider ID/revision and allow blank connection
fields. Success copy and draft clearing wait for the authoritative reread;
unconfirmed rereads retain the draft and block further writes. The default model
is never added to the save request or changed implicitly. Renderer behavior is
shared by macOS and Windows; native/runtime evidence is separate.

`OpenCodeModelsPanel.test.tsx` owns saved-connection refresh, explicit selection,
manual preservation, repeated/failed/stale fetch, changed-draft rejection,
provider isolation, replacement/new-connection validation and failed save reread.
`featurePorts.test.ts` owns the optional identity mapping and rejection of extra
authority/credential fields. Shared `GroupedModelChips` adds optional
`selectedIds` and `selectDisabled`; existing `selectedId` callers keep their
single-selection behavior.
