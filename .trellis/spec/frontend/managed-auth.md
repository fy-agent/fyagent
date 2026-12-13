# Renderer Managed Account and Authentication Contract

## 1. Scope / Trigger

Applies to Renderer `/auth`, managed official accounts, software connections, model-request source UI, managed login sessions, account removal previews, and Codex/Grok Build/OpenCode entry points routing to the central account surface.

Primary owners.

- `src/shared/features/managed-auth.ts`
- `src/shared/platform/tauri/feature-ports/managedAuth.ts`
- `src/shared/features/queries.ts`
- `src/pages/auth/**`
- `src/shared/config/navigation.ts`
- `src/app/primaryPages.tsx`

External Agent-owned auth stays under [Renderer External Agent Auth UI](./agent-auth.md). [Managed Auth Core](../backend/managed-auth.md) owns native credentials, OAuth, refresh ownership, and recovery. [Managed Auth Login](../backend/managed-auth-login.md) owns provider login sessions, [Managed Auth Consumers](../backend/managed-auth-consumers.md) owns software projection, and [Managed Account Proxy](../backend/managed-account-proxy.md) owns explicit OpenAI/xAI binding plus `fyagent_proxy` routing. This contract owns strict wire parsing and UI presentation and never treats browser fixtures or mock IPC as native auth evidence.

## 2. Signatures

`ManagedAuthPort` is the only Renderer managed-account transport.

```ts
interface ManagedAuthPort {
  getOverview(): Promise<ManagedAuthOverview>;
  getAccountQuota(accountId: string): Promise<ManagedAuthAccountQuota>;
  startLogin(request: StartManagedAuthLoginRequest): Promise<ManagedAuthLoginSessionSnapshot>;
  getLoginSession(sessionId: string): Promise<ManagedAuthLoginSessionSnapshot>;
  cancelLogin(sessionId: string): Promise<ManagedAuthLoginSessionSnapshot>;
  reopenLogin(sessionId: string): Promise<ManagedAuthLoginSessionSnapshot>;
  confirmLogin(sessionId: string, confirmationId: string): Promise<ManagedAuthLoginSessionSnapshot>;
  switchLoginMethod(sessionId: string, method: ManagedAuthLoginMethod): Promise<ManagedAuthLoginSessionSnapshot>;
  setDefaultAccount(accountId: string, expectedRevision: string): Promise<ManagedAuthMutationResult>;
  previewAccountRemoval(accountId: string, expectedRevision: string): Promise<ManagedAuthAccountRemovalPreview>;
  removeAccount(previewId: string, accountId: string, expectedRevision: string): Promise<ManagedAuthMutationResult>;
  applyConnectionAction(request: ManagedAuthConnectionActionRequest, previewId?: string | null): Promise<ManagedAuthMutationResult>;
  previewConnectionAction(request: ManagedAuthConnectionActionRequest): Promise<ManagedAuthConnectionActionPreview>;
}
```

No `getActiveLoginSession`, `mutateAccount`, or `mutateConnection` exists. Active sessions arrive on `overview.activeSessions`. Mutation `operationId` is a hyphenated UUID v4 and never authorizes resubmission.

```ts
interface ManagedAuthConnectionActionRequest {
  connectionId: string;
  expectedRevision: string;
  action: ManagedAuthConnectionAction;
  accountId: string | null;
}

interface ManagedAuthRemovalReceipt {
  refresh: "completed" | "unknown";
  connections: "completed" | "unknown" | "not_started";
  nativeSignOut: "not_requested";
  local: "completed" | "unknown" | "not_started";
  serverRevocation: "unsupported";
}
```

Only `connect_account`, `switch_account`, and `reapply_account` pass non-null `accountId`, while `adopt_external` passes null. Both external-login actions need a fresh UUID v4 connection preview ID at apply time, separate from removal preview IDs (`mp1:` plus 32 lowercase hex digits) and login review `confirmationId`.

Closed providers are `openai | xai | github_copilot`. Closed consumers are `codex | grokbuild | opencode | fyagent_proxy`. Overview separates three non-interchangeable families.

```text
accounts      // official identities and account health
connections   // software/provider-slot connection to a managed credential
requestMode   // where a consumer currently sends model requests
```

An account can be ready while a connection needs restart, and Codex can retain an official account while its request mode is third-party API.

## 3. Contracts

### Central route and navigation

- `/auth` is a lazy-loaded primary route sharing visited-route keep-alive, visibility gating, prefetch, and selection rules with Agents, Models, Skills, MCP, Prompts, and Memory.
- Primary navigation label is `账号与认证`. Direct links carry only closed view, account ID, consumer ID, and closed Agent-return tuple. Free-form return URLs, native paths, commands, and provider URLs are invalid.
- Wide layouts use existing master-detail/split primitives. Narrow layouts use list view plus explicit detail/back transition so actions never hide in horizontal overflow.

### Information architecture

- Top-level distinction is `账号` versus `软件连接`.
- Account rows show provider identity, login label, health, default state, and connection count. Quota/profile availability never redefines login health or reorders accounts by short-lived usage.
- Account rows claim connected only for matching `connected` slots without pending restart or `native_projection_unavailable`. Page header shows one prioritized account/connection/source status while rows retain details.
- Account detail lists linked and matching unlinked software for the same provider. Linked means live-connected (`accountId` matches and `authStatus` is not `disconnected`). Current Codex summaries emit null `accountId` for saved accounts without matching live binding, never backfilled from first account, default, or login hint. Keep older disconnected summaries naming a saved account connectable, offering `connect_account` or `switch_account` only when advertised. If that slot offers `disconnect`, label it 「恢复第三方模型来源」 to restore the unofficial top-level selector without connecting official login. Linked cards expose closed bound-account actions (`switch_account`). `switch_to_official` is a retained wire value, not an advertised account mutation. Ready accounts may start `connect_consumer` login for matching consumers not yet connectable from saved purpose only when native provider summary advertises it and the disconnected slot is readable/projection-capable. Gated Grok slots are neither connect/relogin shortcuts nor live linked connections. The page never auto-connects on login or installs software.
- Connection rows show bound official account/provider slot, current request source, preserved official session flag, user-facing renewal owner, pending restart, and closed actions.
- Connection `targetId` of `null` means unbound to a lifecycle install target, not missing software. Never render “未检测到可管理的安装实例” from null or install software as a side effect.
- Internal terms (SecretRef, credential ID, refresh-token lineage, projection generation) never appear in copy or DOM. Native-resolved display paths appear only in explicit file-impact controls, never renderer-controlled write targets.

### Saved Codex request source

`pages/auth/CodexRequestSource.tsx` composes the provider-summary query and `shared/features/change-plans-ui/ChangePlanWorkspace.tsx` as the sole saved Codex Provider-switch entry. Models stays editor, not a second account manager. Source switching never alters official login identity. [Renderer Change Plan Workspaces](./change-plan-workspaces.md) owns shared preview/apply admission, Query observation, cancellation, cache, and terminal delivery.

- ConnectionsView keeps Codex workspace mounted across consumer/tab changes under `PersistentSurface` and stops auto-reads when hidden.
- Terminal jobs reread provider summary and overview. Either failure keeps the job, blocking state, and read-only retry. Changed `currentId` must not hide the causing job.
- Official-account mutations/login invalidate affected provider summaries and OpenCode model snapshots. Active owners reread while hidden stay stale until reactivated. Cached errors never tear down an in-flight source job.
- Models/Auth links carry only the validated Agent-return tuple, never arbitrary return URLs, secrets, or paths.
- Freeze selected source's native `writeTargets` with preview and show before apply, disclosing any generated model catalog separately. Official connect/switch comments only top-level `model_provider` independently of auth-file delta. Saved source selection may patch source-owned model/provider fields without replacing the official auth file. See [Codex Request-Source Selection](../backend/codex-source-selection.md).

`tests/renderer/pages/auth/CodexRequestSource.test.tsx` covers single apply, both readbacks, failure/retry without rewriting, unknown admission, hidden reads, and return context. `AuthPage` tests verify reverse invalidation after switching back to official. Shared regressions live in [Renderer Change Plan Workspaces](./change-plan-workspaces.md#6-tests-required).

### Strict wire boundary

[Managed Auth Login](./managed-auth-login.md) owns login-stage parsing, startup feedback, and login-dialog observation, and its nullable Preparing contract also governs overview active-session recovery.

- `managed-auth.ts` parses every native response from `unknown`, enforcing exact contract version, exact key set, closed enums, bounded labels, canonical opaque IDs/revisions, and valid timestamps.
- Overview parser validates cross-resource references, unique IDs, connected-account counts, at most eight unique active sessions, and provider/consumer compatibility. `connectedConsumerCount` equals unique `connections[].consumer` values matching that `accountId`, including a `fyagent_proxy` slot still naming the account while `authStatus=disconnected` and `requestMode=none`. `requestMode=none` rejects leftover `requestProviderLabel`. Backend admits at most one non-terminal session per provider while one OpenAI and one xAI session may coexist. Malformed references reject the complete snapshot.
- Login snapshots never expose auth URLs, callback URLs, OAuth code, state, verifier, device auth ID, token, native path, or raw error. Device-code snapshots expose only bounded user code and validated query-free HTTPS verification URI matching the closed provider summary host.
- Request payloads contain only opaque IDs, expected revisions, and closed actions, never credentials, paths, commands, arguments, env vars, or arbitrary URLs.
- `awaiting_confirmation` carries `review`. Show reviewed identity and workspace, sending only current session and confirmation IDs to `confirmLogin` after explicit acceptance. Mismatches, cancellation, timeouts, or stale reviews cannot approve replacement. New authorizations stay scoped to the selected consumer.
- Validate preview ID, action, account, connection, and revision against request. Require disjoint unique `writeTargets` and `preservedPaths`, reject any advertised write for `adopt_external`, and treat `canApply=false` as refusal even with a preview ID.
- Completed login stages or mutation outcomes accept only `reasonCode=null` or `reasonCode=pending_restart` (`pending_restart` means saved/readback awaiting pickup, not failure). Any other non-null completed reason rejects the whole response. Derive pending connections from the freshly parsed overview, not `pendingRestartConsumers` alone. `partial` and `failed` require a non-null closed reason. Invalid or missing responses leave outcome unknown, requiring overview reread before new choices.

### Codex external login or logout

- Act only on the Codex OpenAI connection. Unsupported/unreadable storage reports `authStatus=unavailable`, `credentialManager=unavailable`, null `accountId` and `officialSessionPreserved`, no pending restart, `native_projection_unavailable`, and only `refresh`. Model sources or saved accounts cannot restore file actions.
- Changed logins report `external_change_detected`, a disconnected Codex-managed slot, and no account ID. Stop stale previews/applies and reread overview while retaining original selection by account ID. Offer cancel and safe reread only while reading or after failure. Late responses never reopen closed dialogs or replace newer choices, and closing discards review. When unavailable or action withdrawn, close and refresh before another preview.
- Offer 「采用外部登录」, 「重新应用所选账号」, and 「取消并保持现状」 when both mutations are advertised, omitting unavailable ones. Focus cancel on entry. Cancel sends no mutation. Adopting leaves both Codex files untouched, preserves current login/logout, and detaches the prior local account, which needs fresh authorization.
- Reapplying replaces external login with the explicitly selected saved account, showing new file impact including selector changes. Missing selected accounts prompt re-selection. Direct reapply starts unselected. Every change, including second drift, requires fresh preview and confirmation.
- A reapply target saved without verified membership (`unverified-v2`) returns `requires_reauth`. Offer a new login for that account or another selection. Keep the original external login and do not tell the user to sign out of it.
- A refused reapply preview with `external_change_detected` asks the user to sign out in Codex first. A refused adoption needs both `external_change_detected` and `identity_mismatch` for this guidance. A changed file alone still invalidates the adoption preview. Keep confirmation disabled and never resubmit. 「重新读取连接」 only reads. After logout follow the newly advertised action, and if only `connect_account` remains, close the obsolete choice and start a new connection preview.
- Retained logins use the unbound Codex slot with sole reason `native_only`, `officialSessionPreserved=true`, `refresh`, and optional `reapply_account`. Show 「当前登录仅保留在 Codex 中」 even without a replacement account, never offering another adoption or implying import. Accepted logouts drop this marker and never name spare accounts as current.
- `codex_exit_required` requires full client exit **before** writing, then a fresh preview. `pending_restart` may follow publication, showing pending status and rereading after exit. Restart acknowledgements, matching files, and `checking` bindings never verify request billing.

### State and mutations

- Fetch a native impact preview before connect, switch, external-change resolution, or disconnect. Show changed/created files, backups, and unchanged paths via `FileWriteDisclosure`. Disable confirmation when absent, stale, failed, or disallowed, confirming once with exact request and opaque `previewId`. Selection, opening, and cancel never write files.
- Changing account selection fetches a new Query-owned preview. Previews stop fetching when hidden and are never reused after confirm. Native owners enforce expiry, request/path binding, and single use.
- OAuth completion says `账号已保存`, not connected. Consumer-purpose logins still require separate impact preview and explicit connect. Login stages show current action plus guidance when users must act, recover, or continue in another window.
- TanStack Query owns overview and active sessions, and URL state owns selected view/account/consumer. Secrets and OAuth material never enter Query state, route state, or localStorage.
- Account quota uses a separate Query keyed by `accountId` and `quotaRevision ?? revision`, enabled only for the visible selected OpenAI/xAI account on accounts view. No polling, retries, focus/reconnect refetch, timer, or second cache. Read once per selection and refresh only on explicit request. Switching accounts discards prior windows, and Query errors hide old results. Only native `stale` responses show older values with age and unavailable refresh status. Use validated `planSummary` only when supplied. Quota revision change or removal discards old readings. Separate subscription windows from usage estimates and invoices. Show 「请重新登录以读取额度」 for `native_refresh_required` and 「登录已失效，请重新登录。」 for expired FyAgent-managed login.
- One hook owns login polling/recovery. Remount resumes backend session without duplicates. Polling stops when persistent route hides, reaches terminal state, or unmounts.
- Native owners revision-check account default/removal and connection actions (Codex combined config/auth revision, OpenCode live JSON/SQLite revision). New previews grant no control over externally replaced entries. Derive status from freshly parsed overview. Previews never prove another process adopted the file.
- `reopenLogin` asks backend to open the official page for the current non-terminal session without exposing auth URLs to renderer.
- Account removal needs an impact preview for the exact account and revision. Changed grants or dependent connections require a new preview. Never hide still-referenced accounts, reread after interrupted removal before retry, and never reconstruct grants from backups.
- When `removal` arrives, validate all five fields and display four outcomes separately. Report refresh stopped/unknown, local detachment alongside `nativeSignOut=not_requested` (other software may stay logged in), local credential cleanup, and with `serverRevocation=unsupported` direct users to provider account settings to revoke access. `refresh` accepts `completed` or `unknown`, and `connections` and `local` also accept `not_started`. Each step starts only after predecessor completion, and local completion must match completed removal outcome. Never infer steps from disappeared rows or missing receipts.
- Scope removal-preview completion to its requesting generation so cancel, replacement, and unmount invalidate stale generations and late results never overwrite the next dialog without altering native revision, `previewId`, or canApply admission. Fast previews update without cancelling shared source entrance, with no minimum loading timer.
- Retain connection mutation results by connection ID so failure/partial on target B never clears target A completion. Failed writes reread overview before retry. Lost responses may follow real writes, so never replay consumed previews or label missing receipts as no change. Refresh-only slots wait for native reconciliation. Retries use latest revision and a fresh one-shot preview. Actions are per-target, not an atomic batch.
- For `refresh_outcome_unknown`, state auto-retry is paused and offer status check plus fresh login. Only `refresh_paused` allows releasing local pause when advertised. Keep `refresh_rate_limited` separate and honor server wait.
- Keep `pendingRestart`, partial completion, external change, unavailable authority, and recovery-required explicit. Starting a browser, writing credentials, or launching software never proves success.
- `completed + pending_restart` keeps positive outcome with a restart-specific next step, never “请稍后重试”, an optimistic connected badge, or a generic failure banner.
- Backend reports Codex `connected` only when live ChatGPT identity matches bound credential. Ready SecretRef with different/missing live identity is saved-not-projected / disconnected. Explicit non-file stores emit `native_projection_unavailable`. Never use credential presence alone for HIL or stronger success claims.

### Agent integration

- Codex, Grok Build, and OpenCode Agent cards act as summary/entry surfaces routing their main action to `/auth` with closed consumer ID, without duplicating account lists, OAuth controls, or connection mutations.
- Grok connection detail owns official CLI handoff via shared AgentAuthPort/session hook. Successful handoff is not verified login or logout. Enable only native-advertised intents, keep logout behind mounted confirmation, and show manual terminal steps and expiry guidance.
- xAI Device Code names the saved FyAgent account and native-advertised consumers without claiming to log Grok CLI in. API Keys remain Models config, and the Models subscription picker uses the same xAI device-code name.
- Claude keeps reviewed Agent-owned login/logout, and QoderWork, TRAE Work, and WorkBuddy keep trusted desktop handoff. The central page never absorbs them without a separately reviewed managed adapter.
- Agent install/lifecycle stays separate from managed auth, and `/auth` never installs software as a side effect.

### Accessibility, responsive behavior and copy

- Tabs, list selection, dialogs, radio groups, code-copy controls, and dangerous actions use semantic roles, visible focus, keyboard access, and translated/stable Chinese accessible names per Renderer language policy.
- Restore focus to the invoking control, or selected tab if a connection action disappears on reread. Copy feedback never moves focus, and reduced-motion disables non-essential motion. Keep controlled Dialog wrappers mounted or use the reviewed `AnimatePresence` boundary with a fresh conditional session key. Closing immediately removes actions and clears session and device-code content. The non-credential provider/purpose chooser may use `exitContent="fade"` for at most 80ms of original inert/aria-hidden content, never a DOM copy or delayed cancellation. Radix releases modality and focus after backing exits. Never abruptly `return null` from an unprotected login wrapper or add another focus owner. Pass the action's origin ref before async work per [Dialog Lifecycle](./dialog-lifecycle.md). Keep connection-action confirmations mounted with `open={connection !== null && action !== null}`, never wrapped in `{action && <ConnectionActionDialog>}`. Pending footer copy uses isolated nowrap buttons per [Motion](./motion-system.md).
- Copy states what is complete, pending, or unknown with one safe next step and never claims login, connection, or routing beyond backend readback evidence.

## 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Browser/non-native runtime | Controlled desktop-only state, never seed authenticated accounts |
| Overview has extra token/path/raw-error field | Reject whole response |
| Connection references missing account/provider | Reject whole response |
| Account says two connections while only one references it | Reject whole response |
| `requestMode=none` carries `requestProviderLabel` | Reject whole response |
| Disconnected `fyagent_proxy` names account and count includes it | Accept, disconnected routing does not drop named slot from count |
| Device verification URI has query, fragment, wrong host, or non-HTTPS | Reject login snapshot |
| More than eight active sessions or duplicate session ID | Reject overview/session chain |
| OpenAI and xAI each have one active session | Accept both, follow selected opaque session ID without merging |
| Second start for provider with non-terminal session | Preserve `operation_conflict`, recover existing provider session |
| Page hidden by persistent routing | Pause auto queries/polling, retain selected UI state |
| Mutation lacks authoritative overview/readback | Keep prior state, show uncertainty, never claim success |
| Stale revision on account/default/removal or OpenCode write | Preserve stale error, reread, require explicit retry |
| Displayed connection revision or preview mismatches | Reject/reread, require fresh confirmation, no optimistic success |
| Codex `disconnected` with saved account, live identity absent/different | Show “账号已保存”, not “已连接”, never count as native pickup |
| Codex preview/apply reports external change | Invalidate old choice, reread, require fresh approval |
| Retained Codex login advertises refresh only | Keep retained-login explanation, offer refresh only |
| Codex must exit before write | State no switch occurred, require new preview after exit |
| Partial mutation lacks reason or receipt missing | Never claim success or auto-resubmit, reread for new decision |
| Removal claims provider revocation or out-of-order steps | Reject invalid receipt |
| Completed login/mutation has `reasonCode=pending_restart` | Accept, render overview, show restart guidance instead of generic retry |
| Completed login/mutation has other non-null reason | Reject as invalid managed-auth data |
| Account removal preview fails | Hide destructive confirmation |
| Connection needs restart | Show saved/pending-restart separately, never claim active use |
| Codex mutation completes with no pending restart | Render returned binding, absent Restart does not mean connected, especially after disconnect |
| Managed Agent summary clicked | Route to `/auth?consumer=<closed-id>`, skip old Agent Auth session |
| Token, OAuth code, PKCE verifier, raw state/command, or unapproved path leaks | Security regression, allowlisted device `userCode`/URI and file-impact metadata are intentional, not replayable credentials |

## 5. Good / Base / Bad Cases

- **Good** External login invalidates a switch preview, rereading still offers the requested account, and reapply opens a new preview.
- **Base** Without a saved replacement, an adopted Codex login offers refresh only, and local removal leaves provider access separate.
- **Bad** Reusing an old preview after closing Codex, substituting the first available account, or calling local cleanup provider revocation.
- **Good** Codex shows selected OpenAI account metadata, `DeepSeek API` request source, and `官方登录已保留` separately without treating credential presence as native pickup.
- **Good** Login saves and reads back the credential with no connection ID or file projection. A separate confirmed connect may then report `pending_restart`, keeping storage, connection, and live pickup distinct.
- **Base** OpenAI login snapshots come from backend sessions. Browser PKCE and Device Code complete after SecretRef readback. Codex projection is gated by effective store, complete material, and live identity readback. Ready credentials with missing/different live identity stay saved-not-projected / disconnected.
- **Base** OpenCode Path B file write plus readback is not a live Desktop connection. Show `pending_restart` / “等待重启”, never `已连接`, while `OPENCODE_EXTERNAL_WRITE_HOT_RELOAD_PROVEN` is false.
- **Bad** Showing `已登录` from an account record, `已连接` from a file write, or `OpenAI Official` while active provider is third-party.
- **Bad** Restoring deleted AuthCenterPanel, Settings auth tab, or Provider OAuth sections. Retained native mutation commands fail closed with `legacy_auth_mutation_disabled` and never imply renderer login/picker UI.
- **Good** Saved official account with non-routing proxy parses when `fyagent_proxy` is `disconnected`/`none` with null label and `connectedConsumerCount` includes that slot.
- **Bad** Excluding non-routing proxy from count or leaving a provider label on `requestMode=none`, leaving the page on 「无法加载账号与认证」 / 「请稍后重试。」.

## 6. Tests Required

```bash
mise run lint
mise run typecheck
mise run test:unit
mise run test:browser
mise run build:renderer
```

Required assertions.

- Valid closed overview/session/mutation variants and strict rejection of unknown keys, bad references, malformed revisions, and forbidden fields. Accept disconnected `fyagent_proxy` with `requestMode=none` and null label when counted, rejecting leftover labels or under-counts.
- Max-eight/unique session parsing, per-provider single-flight, and cross-provider coexistence.
- Tauri command/payload mapping and request/response identity binding, including `managed_auth_get_account_quota` accountId binding, leak rejection, and selected-account quota query/refresh wiring.
- `/auth` routing, nav selection, keep-alive, and browser native-only behavior.
- Account/connection/source separation, login recovery, device-code copy, destructive preview, readback-only success, and pending-restart states.
- Stale account/OpenCode mutations reread before retry, while Codex/Grok metadata actions render returned overview without claiming full CAS.
- Codex `disconnected` with saved account shows “账号已保存”, not “已连接”, never counted as native pickup/HIL.
- Completed login/mutation accepts only null or `pending_restart`, rejects other non-null reasons, and separates pending restart from generic retry.
- Account detail lists matching unlinked slots with connect/switch, including saved-only Codex cards naming this account (“用此账号连接”), while purpose-mismatch Codex slots start `connect_consumer` login with null `accountId`.
- Connection `targetId` of `null` never shows “未检测到可管理的安装实例”.
- ConnectionActionDialog stays mounted with `open={connection && action}` and resets selection only when connection/action/preferred-account scope changes without state-setting layout effects or remounting. `MutationDialogs.test.tsx` covers reopen selection, same-tick double confirm, consumed-preview rejection across reopen, and fresh-preview retry. Auth page never wraps in `{connectionAction && …}`, and pending footer never overlaps 「取消」.
- Disconnected Codex slots advertising `disconnect` display 「恢复第三方模型来源」.
- Managed Agent cards route to `/auth` while Claude and desktop handoff keep their owners.
- Renderer omits retired Provider OAuth and Settings account entries, and native `commands/auth.rs` and `commands/copilot.rs` tests prove compatibility mutation commands fail closed with `legacy_auth_mutation_disabled`.
- Keyboard/focus/ARIA, narrow viewport, and reduced-motion behavior.
- Overview `reasonCodes` render closed-set recovery copy (`secret_unavailable`, `migration_blocked`, `pending_restart`, `external_change_detected`) plus refresh, never generic “temporarily unavailable”.
- Login polling pauses while persistent `/auth` is hidden and resumes without starting a duplicate session.

Focused regressions in `tests/renderer/features/managed-auth.test.ts` and `tests/renderer/pages/auth/{CodexDrift,Page}.test.tsx` cover changed logins during preview/apply, repeated drift, missing accounts, explicit reread after logout, failed/late responses, focus after cancel, retention with/without alternatives, non-file write refusal, no second apply on reread, interrupted removal, all receipt stages, closed error mapping, and real native DTOs for stopped clients and pending restarts.

Browser and mock tests prove renderer behavior only. #503 still requires redacted real-account OAuth acceptance on macOS and Windows covering native credential storage, renewal, client pickup, and request attribution. That evidence remains outstanding.

## 7. Wrong vs Correct

**Wrong**

```ts
const result = await invoke("login", { url, callback, token });
queryClient.setQueryData(["auth"], { loggedIn: true });
```

**Correct**

```ts
const session = await ports.managedAuth.startLogin({
  provider: "openai",
  purpose: "connect_consumer",
  consumer: "codex",
  method: "browser_loopback",
  accountId: null,
});

// One hook resumes/polls opaque session ID. Terminal mutation results replace
// overview only after strict parsing of native readback.
```

**Wrong**

```tsx
if (!open) return null;
return <Dialog open={open} originRef={originRef} onOpenChange={onOpenChange} title="确认操作" />;
```

**Correct**

```tsx
return <Dialog open={open} originRef={originRef} onOpenChange={onOpenChange} title="确认操作" />;
```

Abruptly unmounting an unprotected wrapper bypasses reviewed exit lifetime. Keep controlled wrappers mounted, and follow propagated presence and fresh-session rules in [Dialog Lifecycle](./dialog-lifecycle.md) for conditional editors.
