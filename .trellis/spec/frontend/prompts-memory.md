# Renderer Prompts and Memory Native Business Contract

## 1. Scope / Trigger

Read this contract before changing the Renderer Prompts or Memory pages, their
`FeaturePorts`, query hooks, Tauri/browser adapters, tests, or HTTP preview
assertions.

This is a bounded renderer integration over existing native commands. It does
not authorize new Tauri commands, ACL entries, arbitrary filesystem access,
database migrations, automatic imports, automatic file writes, or cross-tool
memory synchronization. Renderer pages must not import legacy hooks or Tauri APIs
directly; all effects cross `FeaturePorts` and the existing
`src/shared/platform/**` boundary. Reuse is the default: Prompts and
Memory share `FeatureSearch`, `FeatureList`, and Memory type `FeatureTabs`.
New chrome that the other page will need goes in `src/shared/ui` on the
first commit. See [Frontend Reuse](./reuse.md). Static FDE catalogue and
draft-only selection are owned by [Prompt Presets](./prompt-presets.md).

Daily-file selection, missing-date feedback and external-deletion draft
preservation are owned by [Daily Memory Selection](./daily-memory-selection.md).

The selected-Agent `提示词` section may present the existing prompt library,
enable one entry, and link to `/prompts`, but it remains a consumer of this
same `PromptsPort`. It calls `enable`, rereads the selected app, and accepts
success only when the authoritative row is enabled. When `promptAppId` is
absent it renders `此应用暂不支持提示词管理` and never invents a writer.
The prompt projection's local search, selection, pending state and feedback
have a lifecycle keyed by `PromptAppId`; late source operations cannot update
another application's projection. Same-app rerenders retain local state.
Failed or mismatched readback remains non-optimistic. `/memory` uses the common
shell only; its native data, persistence, limits, and directory behavior remain
owned here.

Prompt management owns a closed, single `target=PromptAppId` query field.
Agent entry links carry the directory's `promptAppId` separately from the
return tuple. Use the existing persistent-search and sticky-visible-selection
owners: hidden pages freeze selection, a new explicit target overrides a prior
visit, and a targetless return keeps the last selection. Invalid/duplicate targets
do not select an app. Target changes reset the target's editor/search state while
retaining the source tab; dirty target changes, including same-path navigation,
must pass the same discard blocker before switching. Cover selected-library
writes, invalid targets and dirty cancel/proceed in renderer tests, then repeat
the Agent-to-Prompts route in the final native build.

### Digital persona

The `view=persona` surface shares the prompts route. Read persona documents
by active workspace and scope, and project the existing prompt, installed
skill, MCP and workbench memory sources into a local catalogue. Preserve
each source's authorization, readback and recovery mechanisms. Never expose
MCP secrets or serialize a skill, tool or project memory as a persona document.
Only selected, saved text in the same scope can be assigned as a group.

The `PersonaPort` uses the [native contract](../backend/persona.md). A save
changes the source only. A recorded publication applies to that version and
cannot establish current file contents or model adoption. Preview before
confirming any retry. Group progress by document across resolved files.
Completion requires all of its files to be verified. A missing terminal
report leaves results uncertain. Replay uses recorded events without writes.
Preview equality never counts as verification. Use the current run's per-file
events until the final report arrives, then count each verified destination
once even if another destination of the same document failed. Keep recovery
actions inside the active home above its scrolling list.

## 2. Signatures

Prompts support exactly the native applications whose prompt backends already
exist:

```ts
export type PromptAppId =
  | "claude"
  | "codex"
  | "gemini"
  | "grokbuild"
  | "opencode"
  | "openclaw"
  | "hermes";

export type ManagedPrompt = {
  id: string;
  name: string;
  content: string;
  description?: string;
  enabled: boolean;
  createdAt?: number;
  updatedAt?: number;
};

export interface PromptsPort {
  getAll(app: PromptAppId): Promise<ManagedPrompt[]>;
  getCurrentFileContent(app: PromptAppId): Promise<string | null>;
  upsert(app: PromptAppId, prompt: ManagedPrompt): Promise<void>;
  delete(app: PromptAppId, id: string): Promise<void>;
  enable(app: PromptAppId, id: string): Promise<void>;
  importFromFile(app: PromptAppId): Promise<string>;
}
```

Long-term Memory supports only four stable resource identifiers:

```ts
export type MemoryDocumentId =
  | "openclaw-memory"
  | "openclaw-user"
  | "hermes-memory"
  | "hermes-user";

export interface MemoryPort {
  readDocument(id: MemoryDocumentId): Promise<string | null>;
  writeDocument(id: MemoryDocumentId, content: string): Promise<void>;
  getHermesLimits(): Promise<HermesMemoryLimits>;
  setHermesEnabled(kind: "memory" | "user", enabled: boolean): Promise<void>;
  listDailyFiles(): Promise<DailyMemoryFileInfo[]>;
  readDailyFile(filename: string): Promise<string | null>;
  writeDailyFile(filename: string, content: string): Promise<void>;
  deleteDailyFile(filename: string): Promise<void>;
  searchDailyFiles(query: string): Promise<DailyMemorySearchResult[]>;
  openOpenClawDirectory(subdir: "workspace" | "memory"): Promise<void>;
}
```

Concrete response types may carry native metadata such as existence, modified
time, character limit, or enabled state, but may not widen the identifiers or
paths above.

## 3. Contracts

### Prompt behavior

- The page defaults to Claude when no valid target has been selected. The URL
  owns explicit application selection; the page retains the last visible target
  for targetless returns and does not write it to preferences. The application rail follows
  `PRODUCT_DIRECTORY` prompt members (Grok Build, Codex, Claude Code,
  OpenCode) then `PROMPT_ONLY_DIRECTORY` (Gemini, OpenClaw, Hermes). Claude's
  display name is Claude Code. The rail shows each application's authoritative
  enabled count, not a generic “提示词库” placeholder.
- Search filters the library list only. It must not replace the selected
  prompt with `filtered[0]`. A selected prompt stays in the editor even
  when the current query hides that row or matches nothing. Do not replace
  the editor with the empty-search state while a prompt is selected.
- Each application has an independent prompt collection and live-file query.
  Enabling one prompt uses the backend's single-enabled invariant; the result
  shown in the UI comes from the authoritative reread. After every successful
  write (save, create, import, delete, enable or disable), await cancellation
  with cache reversion for the current application's exact library/live-file
  keys before invalidating and rereading them. Pre-write snapshots, even when
  their native reads finish late, cannot satisfy readback or overwrite its
  result. A failed reread keeps the last successful data and reports uncertainty
  instead of success; other applications' in-flight reads remain untouched.
- Creating and editing happen inline in the detail pane. The prompt body is
  the first readable surface after the compact title row. Name and
  description stay on a secondary identity row and must not sit above a
  min-height textarea that hides the body. The library list uses
  `FeatureList`; the workspace search uses `FeatureSearch`. Deletion and
  dirty-discard use
  the shared ConfirmDialog. An enabled prompt must be disabled before
  deletion. Do not open a Dialog to read or edit prompt content.
- The library toolbar owns new and import actions, including when the library
  is empty. Import is explicit. Initial load only reads; it never imports,
  enables, or writes a prompt.
- `PromptService::upsert_prompt` distinguishes a library-only save from a
  live-state transition using the persisted `prompt.id` and its prior enabled
  state. Creating, editing, or importing a disabled entry preserves existing
  live bytes, metadata, and recovery files; an absent live file stays absent.
  Saving an enabled entry still writes its content. Only a genuine
  enabled-to-disabled transition can clear the live file when no other entry
  remains enabled. Do not infer a disable action merely from a zero enabled
  count after saving a new library row.
- Each explicit import allocates a fresh opaque library ID using the existing
  UUID primitive. A timestamp is display metadata, not uniqueness: repeated
  imports must not replace an enabled row or change its live projection.
  Existing persisted IDs remain valid and are not migrated.
- Renderer-created entries also use `prompt-` plus a fresh 128-bit random
  hex ID rather than timestamps; existing records retain IDs when edited. Preset
  selection creates an unsaved draft and new saves remain disabled.
- The live-file inspector is collapsed by default under the editor. It
  reports the current native file content and is not an editable second
  source of truth. Do not keep it as a third always-open column that steals
  width from the prompt body.
- Prompt descriptions use a multiline textarea. Body, description and expanded
  read-only live content are bounded independent scroll owners; wheeling one
  must not shift surrounding panes. Long editor titles retain their full `title`
  and occupy at most two lines. Compact windows keep name, description, live
  disclosure and actions reachable by wheel and Tab.
- In the prompt workspace's stacked layout, non-editor split wrappers and the
  editor/library panes allow vertical wheel propagation at their boundaries so
  the outer stacked viewport can reveal clipped controls. Body, description and
  live textareas keep `overscroll-behavior: contain`; do not weaken the shared
  split contract or replace physical wheel evidence with programmatic scrolling.
- `tests/browser/prompts-layout.spec.ts` covers 900x600, 1234x732 and 1440x900,
  independent wheel receivers, title bounds, Tab hit testing, live collapse,
  redacted read/write errors and failed-save draft preservation. These controlled
  browser fixtures are not native file-consumption or pixel-diff acceptance.
- Claude Desktop is intentionally absent because the native prompt backend does
  not support it.

### Memory behavior

The fixed resource mapping is:

| Resource ID       | Native resource                 | Editable title/path |
| ----------------- | ------------------------------- | ------------------- |
| `openclaw-memory` | `workspace/MEMORY.md`           | No                  |
| `openclaw-user`   | `workspace/USER.md`             | No                  |
| `hermes-memory`   | `memories/MEMORY.md` / `memory` | No                  |
| `hermes-user`     | `memories/USER.md` / `user`     | No                  |

- Missing OpenClaw long-term files render as not yet created and are created
  only by an explicit Save.
- Only Hermes documents expose enabled switches and native character limits.
  Over-limit content is warned about but remains saveable because the native
  runtime may truncate it.
- Long-term source groups show `MEMORY.md` / `USER.md` in the list. The
  accessible name and editor title keep `OpenClaw ·` / `Hermes ·`. Pass that
  accessible name through `FeatureListItem` `ariaLabel`; do not fork a
  page-local list button to get a different label than the visible title.
- Daily memory is restricted to OpenClaw `workspace/memory/YYYY-MM-DD.md`.
  The adapter validates the filename before invoke, and the backend validates
  it again. Long-term vs daily uses `FeatureTabs`; document and daily files
  use `FeatureList`; daily search uses `FeatureSearch`.
- Daily list and search share the backend's direct read/write/delete filename
  validation: ASCII digits, a real calendar date, and years 0001–9999, matching
  the renderer. Skip non-date names, invalid dates, and directories before
  returning entries. A README or `2026-02-30.md` must not invalidate the whole
  list or search response; valid leap dates and descending filename order stay
  supported. Direct access to an invalid filename still fails before I/O.
- The daily toolbar owns open-today, including when the list is empty.
  Open-today creates no file until Save. Search is debounced by 300 ms. Daily
  deletion always requires shared confirmation.
- Opening the OpenClaw workspace or memory folder uses
  `openOpenClawDirectory`. That is not an HTTP(S) jump; do not route it
  through `ExternalLinkButton`.
- No session inventory, tool scan, refinement draft, cross-tool target, or
  simulated synchronization task belongs in this page.

### Query, write, and navigation behavior

- Optional list/preview descriptions are omitted when absent. Loading and
  selection states do not add subtitles repeating their titles. Memory keeps
  missing-file and dirty badges, not an ordinary `已读取` badge. Failure,
  stale/refresh warnings, native limits and discard/delete confirmations remain.
- Memory editor titles use the shared section token. The existing flex header
  wraps the toolbar as a group before compressing its buttons into unnecessary
  vertical rows; truly narrow toolbars may still wrap. Content and actions stay
  within their pane and the editor retains its own scrolling. The toolbar's
  copy-only `.fy-feature-path` is `width:auto`; the shared metadata-row default
  `width:100%` would force the surrounding actions into separate rows.
- Query keys are partitioned by app, document, daily file, search string, and
  Hermes limits. A mutation invalidates only resources it can affect.
- Each page owns a mutual-exclusion write lock. Repeated clicks while a write is
  pending do not send a second invoke.
- After a successful native write, reread the authoritative resource. If the
  reread fails, retain prior cached data and warn that the write may have
  completed but refresh failed; do not announce synchronized state.
- Application, document, tab, daily-file, and route transitions share the same
  dirty-discard confirmation flow. Do not use `window.confirm`.
  The Prompts library/preset tabs only change the view and preserve the editor;
  applying a preset, not browsing it, requires dirty-discard confirmation.
- Prompts select the application with `CatalogMasterDetail`, not a
  `<select>`. The workspace is a two-pane list + inline editor. Memory is
  a two-pane source/file list + inline editor. Do not keep a third
  “记忆信息” or “使用说明” column. Path, character count, Hermes toggle,
  and directory actions stay in a compact editor head. The body textarea
  fills the remaining pane height with `min-height: 0` and pane overflow;
  do not use a 220/330/450px editor min-height that forces users to drag
  a splitter before they can read. Users must be able to read the body
  without dragging a splitter.
- Prompts and Memory reuse the Renderer `fy-feature-*`, `fy-control-*`, shared UI
  primitives, `CatalogMasterDetail` where a source rail is needed, and the
  shared `SplitPanes` chassis (independent scroll, 14px gutter,
  pointer/keyboard resize). Split-pane children fill the pane and scroll
  inside it; page CSS must not set `height: 100%` without overflow or let
  editor/assignment rows paint past the panel. Page CSS is limited to
  namespaced editor height, scrolling, and responsive arrangement; it must
  not create an independent dark-blue theme.

### Platform boundary

- The Tauri adapter calls only registered, already-authorized native commands.
  It validates app/document/file inputs and parses unknown IPC output before
  returning typed state.
- The browser adapter rejects every operation with a recognizable native-only
  error. Browser UI distinguishes that state from a real empty collection.
- Browser preview data contains no seeded prompts, memories,
  private counts, or simulated successful operations.
  The explicitly labelled static FDE preset browser is available without
  native data; using/saving a preset is disabled until library data is read.

## 4. Validation & Error Matrix

| Condition                                      | Required result                                              |
| ---------------------------------------------- | ------------------------------------------------------------ |
| Unsupported prompt app                         | Reject before native invoke                                  |
| Unknown long-term resource                     | Reject before native invoke                                  |
| Daily filename outside `YYYY-MM-DD.md`         | Reject before native invoke                                  |
| Malformed prompt, limit, file, or search IPC   | Fail closed; render an error, never typed fake state         |
| Browser operation                              | Native-only state, not empty success or sample data          |
| Initial page load                              | Reads only; no import, enable, save, or file creation        |
| Empty collection                               | Application-specific empty state                             |
| Search matches nothing                         | No-results state distinct from empty collection              |
| Missing OpenClaw long-term file                | Not-created state; file remains absent until Save            |
| Enabled prompt deletion                        | Block deletion and require disable first                     |
| Disabled Prompt create/edit/import             | Save library state without live-file or recovery-file writes |
| Last enabled Prompt explicitly disabled        | Preserve existing explicit-clear behavior                    |
| Non-date or invalid-date daily directory entry | Skip in list/search; reject direct read/write/delete         |
| Mutation is already pending                    | Disable/ignore duplicate action; one native invoke           |
| Native mutation fails                          | Preserve baseline; report failure; no success claim          |
| Mutation succeeds, authoritative reread fails  | Preserve cached baseline and show refresh warning            |
| Dirty transition requested                     | Confirm discard before changing app/resource/tab/file/route  |
| Hermes content exceeds native character limit  | Warn visibly but allow explicit Save                         |
| Prompt/Memory page introduces private theme    | Static/style review and browser acceptance fail              |

## 5. Good / Base / Bad Cases

- **Good:** A user enables a Codex prompt, the page rereads Codex prompts and
  its live file, then renders the native single-enabled result without changing
  Claude's cache.
- **Base:** Browser preview opens Prompts or Memory and renders the shared Renderer
  layout with an explicit desktop-capability notice and no business records.
- **Good:** A missing OpenClaw `USER.md` opens as not yet created, stays absent
  during navigation, and is written only after the user edits and saves it.
- **Bad:** The page imports a legacy hook, accepts a typed path, seeds example
  memories, assumes a successful mutation updated the live file, or uses an
  independent gradient/card/button theme.

## 6. Tests Required

Native regressions must check disabled Prompt create/edit/import against real
temporary files (including metadata, missing files, and existing recovery
artifacts), enabled edits and explicit disable, and mixed daily directory
list/search plus invalid CRUD with no file changes. Use the existing isolated
home/test serialization mechanism. Run `mise run rust:test issue_141_`; these
tests complement the renderer contracts and do not replace a branch-built
native application smoke.

Focused Vitest coverage must prove:

- every Prompt command name/payload and all seven app IDs in Agent-catalog
  order (`grokbuild`, `codex`, `claude`, `opencode`, then Gemini / OpenClaw /
  Hermes);
- all four long-term resource mappings, Hermes limits/toggles, and daily
  CRUD/search/open-directory payloads;
- rejection of invalid identifiers, filenames, and malformed IPC output;
- browser native-only errors with no prototype records;
- injected stateful page ports for app/resource isolation, search, CRUD,
  import, enable/disable, authoritative reread, write locks, error states, and
  dirty guards;
- negative assertions for retired prototype/sync/session language and
  page-specific theme material;
- existing ACL registration/permission coverage, with no new capability entry.

Run the complete Renderer and desktop gates listed by
[Quality Guidelines](./quality-guidelines.md), then run `mise run check`. Build and boot
the ordinary production HTTP entry; no offline HTML generator is retained.
A real native smoke is read-only on
the current profile; actual write HIL is not required without an isolated
test-hook profile.

## 7. Wrong vs Correct

Wrong: import native or legacy effects into a page and trust an asserted DTO.

```ts
import { invoke } from "@tauri-apps/api/core";
const prompts = (await invoke("get_all_prompts")) as ManagedPrompt[];
```

Correct: request the closed Renderer port and let the platform adapter validate
unknown data.

```ts
const prompts = await ports.prompts.getAll("codex");
```

Wrong: treat a successful write as a synchronized local state transition.

```ts
await ports.prompts.enable(app, id);
setPrompts((items) => items.map(markEnabledLocally));
```

Correct: invalidate only the affected resources and render the authoritative
reread, with a distinct warning if refresh fails.

```ts
await ports.prompts.enable(app, id);
await Promise.all([refetchPrompts(), refetchLiveFile()]);
```

### Public Prompt import error contract

The native public import reads the resolved source before constructing a fresh
UUID disabled library entry. Only its source-read NotFound, InvalidData and
PermissionDenied/I/O outcomes use fixed missing-file, UTF-8 or file-type/read
permission guidance and say that this import was not performed. Do not infer
this phase from arbitrary writer I/O or raw error text. Other service/DAO
failures remain unconfirmed and ask the user to refresh the library before
retrying. The Renderer forwards only the closed safe messages; arbitrary errors
become the fixed unconfirmed message without paths or contents. Failed import
preserves the existing editor draft and never displays an import-success notice.
Import uses an independent error title and visible page inline feedback without
a duplicate error toast over the editor. Other actions retain their existing
notification defaults. Expanded current-use evidence scrolls the real content
into view and captures its retained value with the source-error header visible.

These UI contracts are defined in the existing Prompt Page renderer tests;
source-read versus DAO-phase behavior is covered by services/prompt.rs tests.
Neither mock failures nor these definitions prove real permission/native runs.
