# First-use Task Canvas and Adaptive Onboarding

## 1. Scope / Trigger

Read before changing first-use presentation, environment probing, local draft
persistence, pre-send confirmation, unknown-receipt recovery, or onboarding
metrics under `src/pages/agents/FirstUseGuide.tsx` and
`src/pages/agents/first-use/`. `AgentsPage` (`src/pages/agents/Page.tsx`)
lazy-loads `FirstUseGuide` on the directory branch for pending users, while
`WorkbenchHome` (`src/pages/agents/WorkbenchHome.tsx`) lazy-loads it for
pending onboarding, task-view revisits (`revisit`), and review jumps
(`reviewTarget`).

[Native First-use State](../backend/first-use-guide.md) owns fresh-install
eligibility and `settings.json` persistence.
[Agent Directory](./agent-directory.md) owns the catalog, full directory scans,
software order, installation flows, and configuration views.
`SelectionRewriteDrawer.tsx` hosts the standalone local editor
`src/pages/agents/selection-rewrite/SelectionRewritePanel.tsx`. Within this
flow `src/pages/agents/firstUseRecommendations.ts` supplies only the closed
`FIRST_USE_OFFICIAL_CLI_COMMANDS` table.

## 2. Signatures

| Symbol | Contract |
| --- | --- |
| `SettingsPort.getFirstUseGuideState()` | Returns `Promise<"pending" \| "dismissed">` via `featureKeys.firstUseGuide` and `useFirstUseGuideState` |
| `SettingsPort.dismissFirstUseGuide()` | Persists dismissal and returns `Promise<"dismissed">`, also invoked by `markFirstUseGuideCompleted` after model setup |
| `FirstUseGuideProps` | Accepts `entries`, optional `inWorkbench`, `reviewTarget`, `revisit`, `onConfigure`, and test-only `taskDelivery`, `draftStorage`, `metricsSink`, `renderSelectionRewrite`, `networkMonitor`, and `clock` |
| `FIRST_USE_PROBE_START_BUDGET_MS` | Constant `300` ms maximum budget to start read-only local probing after first visible mount |
| `FIRST_USE_ENVIRONMENTS` and `FirstUseProbePhase` | Four business states `ready`, `missing_account`, `not_installed`, and `offline`, plus transient `probing` and honest `unconfirmed` |
| `FirstUseBillingSource` | Closed union `existing_live_config`, `official_account`, `personal_api_key`, `custom_gateway`, and `local_model` |
| `WorkbenchSourceSummary` | Verified native direct-dispatch source with `agentId` fixed to `codex`, `billingSource` in `personal_api_key \| custom_gateway \| local_model`, `billingDisclosure`, `isLocalModel`, and `revision` |
| `WorkbenchTaskPort` | Provides `isProjectBound`, `getSource`, `submitTask`, `lookupResult`, `readReview`, `acknowledgeReview`, `getDraft`, `saveDraft`, `clearDraft`, `recordMetric`, `selectionRewrite`, and `forProject(scope)` |
| `probeFirstUseEnvironment` and `classifyFirstUseState` | Read-only environment probe and deterministic four-state classifier in `src/pages/agents/first-use/probe.ts` |
| `inspectExistingAgentConfiguration` and `isLoopbackBaseUrl` | Read-only live-file inspection across supported agents and strict loopback URL parser |
| `useTaskContext` and `TaskContextInspector` | Project-scoped pre-send context inspection (`ports.workbenchContext.inspect`), sensitive-content block, and per-confirmation approval binding |
| `FIRST_USE_OFFICIAL_CLI_COMMANDS` | Exhaustive closed map over all eight `AgentCatalogId` values with copyable npm commands for `claude-code` and `grokbuild` and `null` for the rest |
| `FIRST_USE_SAMPLE_DEMOS` | Static non-sensitive local demo array tagged `kind` equal to `sample_demo` and badge `示例演示` |
| `summarizeFirstUseKpi` | Pure aggregator in `src/pages/agents/first-use/metrics.ts` computing completion rate, 7-day reuse rate, median, P90, and `ready` 30 s / 120 s target compliance while excluding all `sample_demo` records |

The Tauri adapter in
`src/shared/platform/tauri/feature-ports/workbenchTask.ts` validates outgoing
payloads with strict key checks, parses all unknown native responses, and maps
transport failures to closed `RewriteError` codes (mapping unknown
`submit_workbench_task` failures to `pending_verification`). The browser
fallback returns `dismissed` for `getFirstUseGuideState` and rejects native
dismissal and `workbenchTask` methods with the desktop-only notice instead of
simulating persistence.

## 3. Contracts

### Route, startup and readiness

- `AgentsPage` renders `FirstUseGuide` only on the directory branch when no
  valid `target` or `setup` parameter is present and `guideQuery.data` equals
  `pending`. A valid `target` remains authoritative and disables the first-use
  query. Wait for catalog and guide-state settlement before showing the
  directory or guide and before acknowledging `useFrontendReady`.
- A failed guide read opens the ordinary directory. Only a confirmed pending
  state can trigger first-use onboarding. A catalog error, empty catalog, or target mismatch keeps
  the existing directory error, empty, or recovery surface with its own ready
  acknowledgement and never writes dismissal.
- `AgentsPage` lazy-loads `FirstUseGuide` inside `Suspense` and waits for
  `useActiveProject` before mounting it inside `ProjectTaskScope`. The mounted
  `FirstUseGuide` signals `useFrontendReady()` on mount. The chunk-loading
  spinner cannot reveal the native window.
- `WorkbenchHome` lazy-loads the same guide inside `ProjectTaskScope` for
  `view=task` or when the guide is pending and the view is not `projects`.
  A dismissed guide must stay unloaded on project-only startup. The active
  project view signals readiness after its initial local read. A hidden
  persistent view cannot acknowledge readiness. The parent may signal
  readiness when it actually renders retry controls for a task startup error.
- `AgentsPage` starts `useAgentDirectoryScan` only when the route is visible
  and the guide is neither loading nor shown. `FirstUseGuide` runs its own
  read-only probe on visible mount and never invokes directory install actions.

### 300ms probe start and four-state probing

- The 300 ms budget (`FIRST_USE_PROBE_START_BUDGET_MS`) governs starting the
  read-only probe on first visible mount (`probeStartedWithinMs <= 300`), not
  collecting every agent check to completion. The task heading receives focus
  and the draft textarea is immediately editable while probing runs.
- While `probeSnapshot` is `null`, the UI stays in `probing` (`探测中`) and
  never misreports software as `not_installed`. Out-of-order probes are
  discarded via `probeEpochRef` and `workbenchPortEpochRef`.
- `classifyFirstUseState` prioritizes `offline` when `!isOnline`, then `ready`
  when at least one ready endpoint exists, then `missing_account` when an
  installed agent lacks usable model or login configuration, then
  `not_installed` only when at least one agent is confirmed `not_installed` and
  `unconfirmedCount` is `0`, and otherwise `unconfirmed`. Online UI also treats
  a non-null verified `nativeSource` as `ready`.
- Never equate `installed` with model-ready. `installed_not_runnable` maps to
  `missing_account`. An `installed` agent becomes ready only after read-only
  verification of `authState` equal to `logged_in` (for official-only agents or
  as a secondary check) or a live file read.
- Live file inspection for `codex`, `claude-code`, and `grokbuild` reads
  `ports.providers.getSummary(app).live`. Only a matching `live.target` with
  `live.state` equal to `configured` counts as configured. Absent `live`
  fields, mismatched targets, `unreadable` states, or rejected reads stay
  `unknown` even if database provider records exist. `workbuddy`, `opencode`,
  and `omp` use their direct read-only file ports (`getModelIds`,
  `getSnapshot`, and `readConfig`). Probe errors or `unknown`/`unavailable`
  install states become `unconfirmed`, never `not_installed`.
- `isLoopbackBaseUrl` accepts only valid HTTP or HTTPS URLs whose host is
  `localhost`, `127.0.0.1`, or IPv6 loopback, rejecting lookalike hostnames.
  When offline, `phase` stays `offline`, cloud dispatch is blocked, and only a
  verified `directDispatchSource` with `isLocalModel` equal to `true` may be
  submitted after explicit confirmation.

### Source switching, direct dispatch scope and billing disclosure

- Phase 1 direct dispatch inside the workbench accepts only the verified Codex
  source returned by `workbenchTask.getSource()`. Even when other agents
  appear in `probedReadyEndpoints`, a `null` native source keeps the send
  button disabled and surfaces honest scope copy without faking delivery.
  Native `source.rs` currently emits team-policy-authorized Codex sources using
  `personal_api_key` or `custom_gateway` with `is_local_model` set to `false`,
  so do not claim broader multi-agent direct dispatch.
- `FirstUseConnectDrawer` offers source-type selection (`official_account`
  routing to `/connections/sources/auth`, and `personal_api_key` or
  `custom_gateway` routing to `/connections/sources/models`) plus detected
  agents. Opening, switching options, navigating away, or closing the drawer
  preserves 100 percent of the canvas draft text.
- Inspecting an agent from the connect drawer calls
  `inspectExistingAgentConfiguration` before navigation. A `configured` result
  opens a dialog offering `keep` or `replace` with only public file metadata.
  Choosing `keep` persists `dismissFirstUseGuide` first, then opens the model
  view with `intent` equal to `keep` without probing or writing models. An
  `unknown` result offers cancel, retry, or `inspect` without offering `keep`
  or auto-replacing. An `empty` result routes to `?setup=<agentId>` without
  starting installation.
- Non-secret `billingDisclosure` text is displayed on the canvas bar, inside
  the connect drawer, on the pre-send confirmation surface, and on real task
  results. Copy states that FyAgent does not proxy cloud payments or create a
  shared payment pool.
- `updateNativeSource` compares `revision`, `agentId`, `billingSource`,
  `modelId`, `baseUrl`, `isLocalModel`, and `billingDisclosure`. Any source
  change invalidates an open pre-send confirmation. `handlePrepareSubmitTask`
  re-fetches `getSource()` before opening confirmation, and a `source_changed`
  backend rejection preserves the draft, warns the user, and re-probes.

### Secrets, protected inputs and clipboard or bus boundaries

- User draft text and real model outputs are never written to
  `window.localStorage`, telemetry, or logs. `recordMetric` and `metricsSink`
  receive metadata only (no prompt text, output text, secrets, or paths).
  `draftFromResult` receives only `(scope, requestId)`. All native, probe, and
  storage errors render closed Simplified Chinese copy and never expose raw
  native messages or filesystem paths.
- When a project scope is active without injected `taskDelivery`,
  `useTaskContext` and `TaskContextInspector` call
  `ports.workbenchContext.inspect` before send confirmation is enabled.
  Draft sensitivity (`preview.sensitive`), sensitive attached memories,
  oversized payloads (`preview.tooLarge`), `preview.blocked`, or inspection
  failure keep `approval` as `null` and disable final send. Redaction occurs
  only when the user clicks the redact button (`redactedPrompt`), returning to
  the draft and closing the confirmation. Context approvals bind strictly to
  the current confirmation object and are never reused across confirmations.
- `SelectionRewriteDrawer` opens only on explicit user click, closes when the
  route hides, never inherits the first-use canvas draft, and never reads OS
  selection or clipboard text. Before reading `body.value` or selection bounds,
  `SelectionRewritePanel` runs `ordinaryInput` to block disabled or read-only
  editors (except locked snapshot acknowledgement), IME composition, inputs
  carrying any `type` attribute, `autocomplete` values other than `off`,
  `inert` or hidden ancestors, non-`none` `-webkit-text-security` styling, and
  focus inside any other input or editable control. Empty selections and
  boundaries inside UTF-16 surrogate pairs are rejected.
- Native `src-tauri/src/services/workbench.rs` reads only the OS clipboard
  change counter (macOS pasteboard `changeCount` or Windows
  `GetClipboardSequenceNumber`, treating `0` as `UnsafeInput`) when building
  `focus(&window, true)` for selection-rewrite commands, binding `window_id` to
  the counter alongside the global focus `EPOCH` incremented by
  `focus_changed()` in `src-tauri/src/lib.rs`. It never reads clipboard
  contents or pasteboard types.
- Frontend clipboard access is write-only on explicit button clicks
  (`navigator.clipboard.writeText` for copying official CLI commands or
  rewrite results). Neither `FirstUseGuide` nor `SelectionRewriteDrawer` calls
  `clipboard.readText`, subscribes to an ambient OS selection or clipboard bus,
  or passes drafts over a global event bus. The `renderSelectionRewrite` prop
  exposes only an in-canvas React slot over UTF-16 `draft_editor` or
  `real_result` ranges.

### Explicit confirmations, handoff readback and lossless drafts

- `useReportProjectEditing` marks the project as actively editing while a draft
  save or task submission is busy or when non-empty unsaved text differs from
  `savedText`. Applying a saved method from `MethodsDialog` clears any pending
  send confirmation and drops its `methodRun` token on hide, scope change,
  draft edit, or window blur so later sends fall back to ordinary task
  dispatch.
- Task submission is always two-step. Clicking send calls
  `handlePrepareSubmitTask` to re-check focus, visibility, review readiness,
  absence of pending verification, non-empty draft, offline rules, and fresh
  `getSource()`, then opens and focuses the pre-send confirmation section.
  Only clicking `确认发送` dispatches `submitTask` with `explicitUserDispatch`
  set to `true` and a fresh UUIDv4 `requestId`. Window `blur`, hidden
  `document.visibilityState`, hidden `PersistentSurface`, draft edits, new
  probes, online toggles, or source changes invalidate confirmation. In-flight
  requests never promise cancellation or recall, and the draft is kept intact.
- Draft persistence uses `ports.workbenchTask.getDraft`, `saveDraft`, and
  `clearDraft` with UUID `expectedRevision` locking and response validation
  (injected `draftStorage` performs an explicit `loadDraft()` readback check).
  If initial load fails or conflicts with dirty input, save and clear stay
  disabled until the user clicks `重新读取草稿`. Clearing requires
  `ConfirmDialog` pinned to the revision and text captured at dialog open.
  A `stale` rejection keeps both edited input and any displayed result without
  auto-refetching or overwriting.
- When `phase` is `not_installed` or `unconfirmed`, `FirstUseOfficialHandoff`
  renders only native `entry.officialLinks` (never a second URL table) and
  verified `FIRST_USE_OFFICIAL_CLI_COMMANDS`, never calling `startAction`,
  `preflight`, or privileged installers. Link and copy triggers guard against
  re-entry and retire late receipts via a `session` symbol when leaving the
  guide or starting a newer scan. Keyboard activation scrolls only the nearest
  receipt when focus remains on the unmoved trigger. Link or clipboard errors
  never claim completion.
- Returning to window focus or visible state after handoff or source routing
  triggers a read-only re-probe. Returning after installation without live
  config or login must land in `missing_account`, never `ready`, while keeping
  the draft intact and leaving `appUpdater` untouched.
- `SelectionRewritePanel` verifies replace and undo receipts by matching
  `actionId`, `kind`, `confirmedVersion` equal to `documentRevision`,
  `documentRevision` equal to `proof.revision + 1`, and exact `text`. Timeouts
  (60 s) or unverified responses lock mutations until a manual `port.read()`
  reconciles authoritative state.

### Unknown receipts (`pending_verification`) and recovery

- If `submitTask` rejects with `pending_verification` or an unrecognized
  transport error, or if `readReview()` restores a record with `completed`
  equal to `null`, the canvas enters `pendingVerification`, clears any
  unconfirmed result and `confirmedScope`, displays the original `requestId`,
  preserves the draft, disables new sends, and never retries automatically.
- `查询本机结果` calls `lookupResult(originalRequestId)` even if the current
  source changed or became `null`. Native lookup never contacts a remote
  provider. A `null` result or lookup error keeps the pending lock and informs
  the user that absence does not prove the request was unsent. Finding a
  completed reply surfaces it for manual confirmation using the original
  `interactiveAtMs`, including when the reply arrives while backgrounded.
- `我已核对本次请求` unlocks new sends only after `acknowledgeReview` returns a
  validated acknowledgement matching `requestId` (except non-native test
  `taskDelivery` runs). Failed acknowledgement stays locked, `stale` triggers
  `readReview()`, acknowledgement never records real completion, and the next
  send generates a new UUIDv4 `requestId`.
- For project-bound ports (`!taskDelivery && isProjectBound`), `readReview()`
  runs on initial visible mount, project port switch, return from hidden, and
  `stale` mutations. Sending stays blocked until `readReview()` settles. A
  failed read keeps sending blocked until manual `重新检查任务状态` succeeds
  (window focus never auto-clears it). Switching the bound port resets local
  task, draft, and review state and increments epoch counters so late replies
  from an old scope cannot overwrite the new scope. A restored
  `completed` record renders directly for manual confirmation without
  resending.

### First real completion, sample isolation and 7-day reuse

- Built-in sample demos (`FIRST_USE_SAMPLE_DEMOS`) carry the `示例演示` badge
  and `data-result-kind="sample_demo"`. Viewing or switching samples calls no
  model, never overwrites the draft, never calls `workbenchTask.recordMetric`,
  and emits only `sample_demo_viewed`.
- Receiving a real model output (`data-result-kind="real"`) is not completion
  on its own. Only clicking `确认结果有效` records completion. On the native
  port, `FirstUseGuide` awaits `workbenchTask.recordMetric` (where native
  `delivery.rs` verifies project ownership, non-rewrite kind, a completed
  terminal receipt in the delivery journal, matching `environment` and
  `interactiveAtMs`, valid timestamps, and readback persistence) before setting
  `confirmed` to `true` and emitting `real_task_confirmed` to `metricsSink`.
- Timing always uses the original `interactiveAtMs` even across restarts or
  `lookupResult` recovery, with `confirmedAtMs` clamped to at least
  `interactiveAtMs`. Failed or `stale` confirmation never fakes completion.
  Only a confirmed native result matching the active `taskScope` in
  `inWorkbench` mode exposes `draftSourceRequestId` to `MethodsDialog`, and a
  subsequent `pending_verification` or scope switch revokes it.
- `summarizeFirstUseKpi` excludes 100 percent of `sample_demo` records from
  completion rate, `sevenDayReuseRate`, median, P90, and `ready` target
  compliance (30 s median and 120 s P90), reporting `null` rates and booleans
  when zero real sessions exist. Count an incomplete real attempt only in
  the completion denominator. Reuse requires a completed, mature sample.
- `useFirstUseObservation` joins the first settled environment with a real
  nonblank edit or deliberate send. Input during probing waits for a confirmed
  phase. Ignore late probes from a hidden or replaced view. A later probe
  must preserve the initial environment. Submitting a task never waits for
  an observation. A subsequent real action may retry a rejected observation.
- `readLocalFirstUseKpi` reads the scoped port and uses the shared sample
  parser. Null means no eligible attempt. Missing capability, malformed data
  and read failures must remain distinguishable from an empty sample.
  See [device-local measurements](../backend/first-use-guide.md) for the
  native response, atomic receipt updates and seven-day window.

### Dismissal, focus and visual tokens

- Skip (`跳过，进入工作台`) and full directory (`查看全部软件`) share the
  guarded `dismissFirstUseGuide()` path with synchronous re-entry blocking and
  disabled controls. Revisit mode navigates directly without writing dismissal.
  Save failures keep the canvas and draft with safe retry copy. Hidden
  completion updates `featureKeys.firstUseGuide` without stealing focus or
  starting directory scans.
- Focus moves to the guide `<h1>` on visible display, to the pre-send
  confirmation `<h2>` when opened, back to the send trigger on cancel when
  focus falls to `document.body`, and to the directory heading on visible
  dismissal in `AgentsPage`. Reuse `Button`, `PressableButton`, `Dialog`,
  `ConfirmDialog`, `BrandIconFrame`, and semantic tokens. Keep local
  `64px` / `48px` brand sizing tokens on `.fy-first-use-guide` and `44px` /
  `32px` on `.fy-first-use-drawer-agent`.

## 4. Validation & Error Matrix

| Condition | UI and Port Behavior |
| --- | --- |
| Pending guide on `/agents` with valid catalog | Show task canvas with no directory flash and no premature ready signal |
| Explicit `target` or `setup`, dismissed guide, or failed guide read | Show configuration view or ordinary directory with no guide dismissal write |
| Catalog error, empty catalog, or unresolved target | Keep directory error, empty, or recovery UI and its ready signal |
| Probe in flight after mount | Show `探测中`, keep draft editable, never display `未检测到已装软件` |
| Probe fails or install state `unknown` / `unavailable` | Show `状态待确认` (`unconfirmed`), keep safe copy, never claim `not_installed` |
| Installed without live config or login, or `installed_not_runnable` | Show `缺账号/模型` (`missing_account`), preserve draft across connect drawer |
| Other agent ready while native Codex source is `null` | Show detected agent and Phase 1 Codex boundary, keep send disabled |
| Offline with cloud-only source vs verified loopback source | Stay `offline`, block cloud send, allow explicit local-model send only when `isLocalModel` is `true` |
| Draft or memory marked sensitive, oversized, blocked, or context inspect fails | Keep `approval` null and disable `确认发送` until user edits, excludes, redacts, or retries |
| Protected input, password field, IME composition, or bad UTF-16 range in rewrite drawer | Reject before reading text or bounds, show safe notice, make zero port calls |
| Window blur, page hide, draft edit, probe epoch, online, or source change | Invalidate pre-send confirmation and require fresh confirmation |
| Initial draft read fails or conflicts with dirty text | Disable save and clear until manual `重新读取草稿` succeeds |
| Draft save or clear returns `stale` or readback mismatch | Keep current draft and real result, require manual reload, never auto-overwrite |
| `submitTask` returns `pending_verification` or unknown transport error | Lock new sends, show original `requestId`, allow `lookupResult` or `acknowledgeReview`, never auto-retry |
| `readReview()` pending or failed on project-bound port | Disable sending until settled or manual `重新检查任务状态` succeeds |
| `acknowledgeReview` or `recordMetric` fails or returns `stale` | Keep lock or unconfirmed state, re-read review on `stale`, never fake success |
| Sample demo opened or switched | Keep `示例演示` badge, preserve draft, call no model and no `recordMetric` |
| Dismissal fails or finishes while hidden | On visible failure keep canvas and draft for retry, on hidden finish update cache without focus or scan |

## 5. Good / Base / Bad Cases

### Good

Open directly into an editable task canvas, start read-only probing within
300 ms, disclose model and billing before explicit send confirmation, lock
unknown receipts against duplicate billing until verified, and record real
completion only after manual confirmation persists.

### Base

Resume an unfinished guide at the task canvas, restore any encrypted local
draft without `localStorage`, recover pending or completed-unconfirmed
project reviews on restart, and let the user inspect sample demos or skip into
the workbench or full directory without losing edits.

### Bad

Show the retired three-option questionnaire, treat installed software or a
database-only provider entry as live-ready, auto-retry an ambiguous model
request, count sample demos or unconfirmed outputs toward completion or 7-day
reuse metrics, read OS clipboard contents, or store drafts in `localStorage`.

## 6. Tests Required

Run fast frontend verification with
`mise run typecheck && mise run lint && mise run test:unit`, and run browser
verification with `mise run test:browser`.

- `tests/renderer/pages/agents/FirstUseGuide.test.tsx` verifies direct canvas
  mount without the legacy questionnaire, `probeStartedWithinMs <= 300`,
  probing-vs-uninstalled honesty, verified Codex source isolation, two-step
  send confirmation, blur/hide/source-change invalidation, no in-flight cancel
  promise, versioned draft save/clear/stale/reload readback,
  `pending_verification` locking, original-`requestId` `lookupResult`,
  verified `acknowledgeReview`, project-bound `readReview` gating and scope
  isolation, manual `recordMetric` confirmation with original timing,
  sample-demo isolation, #467 handoff keyboard receipt and re-scan rules,
  live-config keep/replace/unknown protection, independent rewrite drawer
  isolation, and `MethodsDialog` `draftFromResult` gating.
- `tests/renderer/pages/agents/firstUseProbe.test.ts` verifies strict loopback
  URL parsing, DB-only vs live-config separation, all four business phases plus
  `unconfirmed`, `installed_not_runnable`, and read-only zero-write probing.
- `tests/renderer/pages/agents/firstUseMetrics.test.ts` verifies 100 percent
  `sample_demo` exclusion, per-environment completion and 7-day reuse math,
  and 30 s median / 120 s P90 compliance calculation.
- `tests/renderer/pages/agents/Page.test.tsx` verifies `AgentsPage` startup
  readiness gating, failed guide-read fallback, catalog error readiness,
  explicit `target` bypass, duplicate dismissal blocking, hidden dismissal
  reconciliation, native `workbenchTask` wiring, project-scoped `readReview`
  startup lock, and returning-directory rewrite drawer entry.
- `tests/renderer/pages/agents/SelectionRewritePanel.test.tsx` and
  `tests/renderer/pages/agents/TaskContextInspector.test.tsx` verify protected
  and password input refusal before DOM value reads, UTF-16 boundary checks,
  receipt verification, and fail-closed sensitive or oversized context checks.
- `tests/browser/first-use-guide.spec.ts` verifies Chromium and WebKit
  reachability across light/dark themes and `1232x700` / `900x600` viewports,
  Option-Tab WebKit navigation, read-only single probe per eight catalog
  agents, isolated sample preview, draft preservation, skip to `/workbench`,
  and dismissal into the 8-card software directory with loaded `64px` / `48px`
  artwork.
- `tests/browser/navigation-performance.spec.ts` checks production startup
  in the pending and dismissed states, the first usable surface at readiness,
  the absence of guide requests on project startup, on-demand guide loading
  and persisted completion. Both host routes must keep the guide out of their
  static imports in `scripts/verify-route-chunks.mjs`.

Automated renderer tests, mock ports, and browser fixtures do not prove real
macOS or Windows fresh-install eligibility, real OS installer or CLI setup
execution, real OS clipboard sequence or focus permissions, real human billing
or third-party API charges, or mature real-user 7-day reuse and 30 s / 120 s
field latency observations. Never report those real-world checks as passed from
unit or browser-fixture evidence.

## 7. Wrong vs Correct

### Wrong

Checking `localStorage` for onboarding eligibility or draft storage, equating
300 ms probe start with full scan completion, enabling direct send for any
probed agent when `workbenchTask.getSource()` is `null`, auto-retrying after
`pending_verification` or a transport error, reading `navigator.clipboard.readText`,
counting sample demos or unconfirmed outputs as first real completions, or
claiming mature 7-day reuse and real billing from unit fixtures.

### Correct

Keeping native first-use state and project-scoped `WorkbenchTaskPort`
authoritative, starting read-only probing within 300 ms while rendering
`probing` honestly until settlement, restricting Phase 1 direct dispatch to
verified Codex sources with pre-send billing and context inspection, binding
unknown receipts to original `requestId` lookup or explicit verified
acknowledgement without auto-retry, limiting clipboard access to native change
counters and user-triggered writes, recording real completion only after manual
persisted confirmation, and keeping fixture evidence distinct from real-device,
real-billing, and mature 7-day cohort observations.
