# Renderer Shared Assignment Contract

## 1. Scope / Trigger

Read this contract before changing the Renderer target order, assignment DTO
defaults, shared switch/radio UI, pending-state behavior, serialized mutation,
or authoritative reread used by Agent, Skill, and MCP views.

Primary owners are:

- `src/shared/features/directory.ts` for the closed seven-target IDs/order;
- `src/shared/features/assignments.ts` for Skill/MCP assignment projection;
- `src/shared/features/assignment-items.ts` for the shared resource identities,
  and `controls/useAssignmentActions.ts` and `controls/useAssignmentRecovery.tsx`
  for recorded assignments and read-only receipt recovery;
- `src/shared/ui/AssignmentPanel.tsx` for shared switch/radio rendering;
- `src/shared/ui/BulkAssignmentPanel.tsx` for shared bulk action presentation;
- `src/shared/features/controls/BulkAssignmentDialog.tsx` and
  `src/shared/features/bulk-assignment.ts` for management-page preview/confirmation;
- `src/shared/features/ports.ts` for `SkillsPort` and `McpPort`;
- `src/pages/agents/AgentAssignmentSections.tsx` for the current
  target-bound Skill/MCP mutation composition.

Feature contracts remain in [Renderer Skills](./skills.md) and
[Renderer MCP](./mcp.md). Native ordering and cross-resource failure semantics
remain in [Skill Management](../backend/skill-management.md) and
[MCP Management](../backend/mcp-management.md).

## 2. Signatures

The Renderer presentation target set and order are closed:

```text
qoderwork | trae-work | workbuddy | grokbuild | codex | claude | opencode
```

`SKILL_TARGET_IDS`, `MCP_TARGET_IDS`, and `SUPPORTED_APP_IDS` share that order.
`createMcpAssignments()` returns exactly those seven booleans.
`createSkillAssignments()` returns those seven plus compatibility-only
`claude-desktop=false` and `openclaw=false`; the extra fields are not Renderer
rendered targets.

The shared panel has two explicit modes:

```ts
type AssignmentPanelProps =
  | {
      mode?: "switch";
      targets: readonly { id: AssignmentTargetId; label: string }[];
      apps: Record<string, boolean | undefined>;
      onToggle(id: AssignmentTargetId, enabled: boolean): void;
      disabled?: boolean;
      disabledTargets?: readonly AssignmentTargetId[];
      labelSuffix: string;
      dialogOriginRef?: DialogOriginRef;
    }
  | {
      mode: "radio";
      targets: readonly { id: AssignmentTargetId; label: string }[];
      value: AssignmentTargetId;
      onChange(id: AssignmentTargetId): void;
      disabled?: boolean;
      ariaLabel: string;
    };
```

`BulkAssignmentPanel<T extends SkillTargetId>` receives the same readonly target
list, `disabled?`, `onToggle(target:T, enabled:boolean):void` and optional
`dialogOriginRef`. It has no state/port authority.

The standalone legacy mutation helper retains this signature.

```ts
useAuthoritativeAssignmentMutation<TItemId, TSnapshot>({
  mutate: (itemId, enabled) => Promise<boolean | void>,
  reread: () => Promise<{ data: TSnapshot | undefined; error: unknown }>,
  readValue: (snapshot, itemId) => boolean | undefined,
}) -> {
  busy: boolean;
  pendingId: TItemId | null;
  run(itemId, enabled): Promise<
    | { status: "confirmed" }
    | { status: "rejected" }
    | { status: "busy" }
  >;
}
```

The simple ports retain their legacy signatures. Agent switches and additional installation targets use the recorded assignment contract below.

```text
SkillsPort.toggleApp(skillId, targetId, enabled) -> boolean
McpPort.toggleApp(serverId, targetId, enabled) -> void
```

## 3. Contracts

### Target projection and rendering

- The target registry in `directory.ts` owns Renderer order and labels. Feature pages
  do not maintain independent arrays or reorder targets from observed data.
- The target unions/tuples provide a compile-time closed set for normal Renderer
  call sites. `createSimpleFeaturePorts` is a thin typed adapter and does not
  runtime-parse a target before IPC; a value forced through the TypeScript
  boundary is forwarded and the native Rust enum remains the runtime rejector.
  If a future URL, JSON, storage, or plugin value can supply a target, parse it
  before invoking the Port rather than assuming the TypeScript annotation is a
  runtime guard.
- Native DTOs can round-trip nine target flags, while Renderer deliberately displays
  seven. Gemini/Hermes or compatibility fields must not appear merely because
  they exist in a native row.
- `AssignmentPanel` renders semantic switches for switch mode and one
  radiogroup for radio mode. Labels are visible, inputs remain accessible, and
  the whole panel honors its `disabled` prop. Switch mode additionally honors
  optional `disabledTargets` per target; radio mode is unchanged.
- The shared component has no native-path, installation, persistence, or
  per-target capability logic. Feature pages decide whether it is available and
  supply any `labelSuffix` evidence and observed per-target disabled list.
  Skills uses fresh `readOnlyTargets` to disable linked projections only;
  source `readOnly` alone does not disable ordinary target assignment. Native
  guards preserve parent/leaf links and their referents, including formerly
  owned links. Observation fields are not persisted assignment flags.
- The two Skills observation Port methods now strictly parse read-only metadata
  (all nine native IDs accepted, seven displayed) as described in
  [Renderer Skills](./skills.md). This response parser does not add runtime
  parsing to the target mutation request described above.
- `BulkAssignmentPanel` composes existing Buttons and target order. Each target
  has a named group and one atomic enable/disable pair. Native mutations,
  serialization, progress and readback remain in the page; resizing never
  invokes callbacks or resets assignment state. Optional origin refs reach
  both real buttons before the callback runs.
- Shared bulk rows default to name-above-actions, including without container
  queries. At `fy-bulk-assignments` content widths of 231px and above they all
  use name/action columns. This one threshold replaces per-name Flex wrapping;
  one short label must not stay inline while peers wrap. Button pairs never
  split independently and labels may wrap naturally. `features.css` owns the
  rule; spacing uses `--fy-assignment-row-gap` and shared space tokens.

### Standalone legacy mutation helper

- One hook instance permits only one pending item. `pendingRef` rejects a
  concurrent `run` with `{status:"busy"}` before calling the native mutation.
- A mutation is confirmed only when `mutate` does not return `false`, `reread`
  has no error, and `readValue(reread.data, itemId)` exactly equals the requested
  boolean.
- A thrown mutation, explicit `false`, reread error, missing value, or readback
  mismatch returns `{status:"rejected"}`. The helper attempts one additional
  best-effort reread in the failure path so the feature can converge to current
  authority.
- The hook exposes only `pendingId`/`busy`; it does not apply an optimistic
  assignment value or claim rollback. Feature state must be replaced by the
  reread snapshot, not by the click intent.
- `pendingId` is cleared in `finally` for every confirmed, rejected, or thrown
  path. A rejected result may coexist with a changed durable/native value when
  the backend operation crossed a non-atomic boundary; the feature must show
  the reread state plus an error/retry affordance.

### Current feature bindings

- Management-page bulk assignment uses the separate `BulkAssignmentDialog` /
  `executeBulkAssignment` preview flow: explicit rows, frozen single-target
  intent, same-tick pending ref, whole-preview then per-row fresh drift checks,
  and confirmation after exact identity/all-flag readback. A selected read-only
  target is refused; a linked source alone is readable for ordinary projection.
  Per-row failed/drift/read-only/unreported items need a fresh preview; no
  optimistic state or atomic rollback is claimed. This does not change the
  presentational `BulkAssignmentPanel` contract.
- `AgentSkillsSection` and `AgentMcpSection` bind `entry.assignmentId` and
  call `useSingleAssignmentAction` in explicit apply mode. Recheck installation
  on the click. Missing or unknown installation never saves a preference.
  Route Skills through `changeSnapshots.assign("skill.bulk", args)` and MCP
  through `changeSnapshots.assign("mcp.toggle", args)` with a fresh operation
  ID, the displayed identity and the observed source revision when available.
- On entry, check pending assignments before enabling writes. Require an explicit
  readback flag for the exact item, including when disabling. A lost reply,
  missing item or flag, or uncertain acknowledgement keeps the cell locked for
  read-only verification. Never include a raw exception in feedback. Keep the
  existing success and WorkBuddy trust messages for confirmed changes only.
  Show that locked cells can be checked without resubmitting. Bind the result
  to the checked item, including after remount or an intervening success.
  Notify the WorkBuddy section once per operation for a confirmed, active MCP
  enable in the acknowledged changed indices after a matching page read.
  Never prompt for a preference, downgrade, failed or unverified result.
  A notification failure cannot change the acknowledgement or block delivery.
- ZIP and discovery install the first target once. Check the inbox and locks
  on every selected target, including single-target installs. Inspect unmanaged
  directory conflicts before a multi-target install and check locks again
  after that scan. An empty reply cannot authorize distribution of a matching
  catalogue entry. Require unique installed IDs, the first active target,
  stable identity, matching nonempty content hashes, matching source revisions
  (64 lowercase hex digits) and any known path before adding another target.
  Installation timestamps and observed file times have different meanings.
  Freeze observed metadata for the remaining targets. Carry forward only
  confirmed target flags and newly observed managed links on that same target.
  Submit one recorded `skill.bulk` per changed target. Verify an
  entirely matching target via read-only `verifyAssignment`. A pending result
  stops subsequent targets. Reopening or checking a receipt cannot repeat the
  installation or assignment.
- Each section header owns its management action, including when its list is empty.
- Management pages may use `AssignmentPanel` for a resource-wide target matrix,
  but the panel remains presentation-only. Real mutations still require the
  domain Port and authoritative reread behavior documented here or in the
  owning feature contract.
- Success/error copy distinguishes `busy`, rejected mutation/readback, and
  confirmed persistence. A checked switch alone is not evidence that a vendor
  process loaded the Skill/MCP server.

## 4. Validation & Error Matrix

| Condition                                                        | Required result                                                                                                                                                          |
| ---------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Typed Renderer code needs a target outside the seven-ID set      | Reject the design; update the shared registry/contract deliberately rather than adding an ad hoc row.                                                                    |
| An invalid target is forced into the thin simple Port at runtime | The adapter currently forwards it; native enum deserialization must reject it before mutation. Add a renderer parser first if an untrusted runtime source is introduced. |
| A second `run` starts while one item is pending                  | Return `busy`; do not call `mutate` or `reread`.                                                                                                                         |
| `mutate` returns `false`                                         | Treat as rejected, perform the failure-path reread, and clear pending state.                                                                                             |
| `mutate` throws                                                  | Treat as rejected, attempt failure-path reread, and clear pending state.                                                                                                 |
| First reread returns an error                                    | Reject and attempt one best-effort reread.                                                                                                                               |
| First reread lacks the item/target or value differs              | Reject and attempt one best-effort reread; do not force the requested value.                                                                                             |
| Mutation/readback matches                                        | Return confirmed and render the reread snapshot.                                                                                                                         |
| Failure reread also throws                                       | Keep the original rejected outcome and clear pending state.                                                                                                              |
| Native operation errors after a partial side effect              | Render current reread authority plus error/retry; never claim atomic rollback.                                                                                           |
| A switch target is in `disabledTargets`                          | Disable that switch without disabling other ordinary targets; global disabled still disables all.                                                                        |
| Bulk preview drifts or lacks a row                               | Refuse initial writes and require a fresh preview; an acknowledgement without exact readback is unconfirmed.                                                             |
| Panel is disabled                                                | All switch/radio inputs are disabled and no feature mutation starts.                                                                                                     |

## 5. Good / Base / Bad Cases

- Toggle one Skill for the current Agent target. Confirm only after the native
  receipt and the explicit readback flag agree.
- When a response is lost after an MCP flag changes, show the observed state
  and the pending notice. Recheck the original operation without resubmitting.
- **Base:** a radio panel changes local install-target selection only; it uses
  the shared semantic radio UI but does not invoke the authoritative mutation
  helper until a real native write occurs.
- **Base:** a compatibility Skill snapshot contains `openclaw`; Renderer keeps it out
  of the seven displayed targets.
- **Bad:** keep separate target arrays in Skills and MCP, optimistically write
  `apps[target]=enabled`, allow two overlapping writes, or treat a success toast
  as proof that the vendor loaded the assignment.

## 6. Tests Required

Required assertion owners include:

- `tests/renderer/features/authoritativeAssignment.test.tsx`: one pending mutation,
  concurrent `busy`, confirmation only after exact readback, two rereads on a
  mismatch, rejected outcome, and pending cleanup;
- shared assignment/component tests: exact seven-target order, compatibility
  fields excluded from rendering, switch/radiogroup semantics, disabled
  behavior, and accessible labels;
- `BulkAssignmentPanel.test.tsx`: seven-target order, two actions per target,
  one callback with correct ID/value/source, and disabled behavior. Browser
  density tests verify actual sizing, grouping and repeated transitions;
- Agent Skill/MCP section tests cover recorded assignments, fixed targets,
  stable resource IDs, explicit disabled readback, missing records/flags,
  safe warnings, pending locks on reopen, and read-only verification.
- `tests/renderer/pages/skills/installationAssignments.test.tsx` covers ZIP
  follow-up assignments, native metadata differences, source changes, unchanged
  target verification and lost replies.
- `tests/renderer/features/bulkAssignment.test.ts` and
  `bulkAssignmentDialog.test.tsx`: preview drift, selected-target read-only,
  all-flag/identity confirmation, same-tick exclusion and partial recovery;
- Skill linked-path/observation Port tests: required observation fields, all
  nine native target values, per-target switch disabling and normal-target access;
- Renderer platform tests: exact valid target-ID transport; native command tests:
  rejection of unknown IDs before mutation. Add renderer-parser rejection tests
  only when such a runtime parser actually becomes an owner;
- backend tests named by the linked Skill/MCP contracts: true write ordering,
  failure/partial-state behavior, and all nine native flags round-trip.

## 7. Wrong vs Correct

Wrong:

```ts
setAssignments((current) => ({ ...current, [targetId]: enabled }));
await ports.skills.toggleApp(skillId, targetId, enabled);
showSuccess();
```

Correct:

```ts
const assignment = useAuthoritativeAssignmentMutation({
  mutate: (skillId, enabled) =>
    ports.skills.toggleApp(skillId, entry.assignmentId, enabled),
  reread: async () => {
    const readback = await installedSkillsQuery.refetch();
    return { data: readback.data, error: readback.error };
  },
  readValue: (skills, skillId) =>
    skills?.find((skill) => skill.id === skillId)?.apps[entry.assignmentId],
});

const outcome = await assignment.run(skillId, enabled);
// Render query data. `confirmed` requires matching reread; rejected never
// manufactures rollback or success.
```
