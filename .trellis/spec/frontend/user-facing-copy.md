# User-Facing Copy

This contract applies to text that a product user or repository visitor reads:

- production Renderer headings, descriptions, notices, dialogs, progress text,
  controls, tooltips, and accessible names;
- native descriptions, error messages and export text shown to users;
- future localization only through the explicit [Localization](./localization.md) contract;
- root READMEs and public documentation under `docs/**`.

It does not prohibit precise engineering terminology in source identifiers,
wire contracts, tests of serialized behavior, backend logs, or internal specs.

## Core rule

Write from the reader's task, not from the implementation that produced the
state.

For each message, include only the information needed to answer the relevant
questions:

1. What is happening or what happened?
2. What changed, or what remains uncertain?
3. What can the reader do next?

Do not narrate how the code proved the result when the proof mechanism does not
change the user's decision.

## Interface copy

### Use outcomes, not implementation commentary

Bad:

```text
已从真实配置回读：WorkBuddy 已启用此 Skill。
当前页面不会保留乐观成功状态。
```

Good:

```text
已在 WorkBuddy 中启用此 Skill。
无法确认 Skill 设置是否已更新。请刷新后重试。
```

The implementation may still perform an authoritative refresh. The interface
states the result or the uncertainty; it does not explain optimistic updates,
readback authority, state convergence, or proof policy.

### Name the object the user can recognize

Keep product terms when users must identify or act on them:

- Provider, Skill, MCP, Prompt, model ID;
- API Key or login state;
- a named application;
- a configuration file or backup when its path or existence matters.

Desktop lifecycle launch is **「打开软件」**, not 「打开应用」 and not a
helper/XPC/transaction label.

Do not expose internal-only concepts (Change Plan/Job IDs, adapters, projections, compensation mechanics, sequence numbers, revisions, digests, opaque tokens, readiness/authoritative/optimistic wiring) or defensive post-action disclaimers that undercut completed operations — e.g., `写入副作用`, `恢复回执`, `权威回执`, `不代表外部软件已加载`, `分配状态不代表连接已验证`, `不代表连接或实际运行`, `尚未确认软件连接`, `安装来源尚未确认`. An internal reason code may map to ordinary language, but the code itself is not user copy.

### Success, failure, and uncertainty

- A success message states the completed outcome. Do not add self-congratulation
  or explain the verification mechanism.
- A failure message states what did not complete and gives a retry, correction,
  or support path.
- An uncertain result must not claim success or failure. State what cannot be
  confirmed, stop unsafe follow-up writes where required, and tell the user how
  to inspect or retry.
- Do not expose raw backend errors unless the contract explicitly marks them as
  safe, actionable display text.

### Agent lifecycle and user-manual installer copy

- The Agent directory is the current install/update/launch UI. Its closed
  Tooling-backed Claude Code and Grok Build CLI actions do not justify a
  second Settings command table. No product exposes npm, Shell, PowerShell,
  WinGet, copy-all or remote-script installation bundles to the user.
- Grok default install copy may state that the official npm package is used,
  without showing registry URLs, integrity hashes, or npm command lines.
- Native CLI install and owner switches are explicit secondary actions.
- Windows vendor-wizard copy states that the installer opened and prompts the
  user to refresh after finishing the setup wizard.
- OpenCode Windows x64 may be offered as a current-user official installer
  (ARM64 remains unavailable), and Claude Code uses its CLI lifecycle. Catalog
  descriptions state supported capabilities concisely; destination labels use
  the product display name rather than internal folder names (`@opencode-aidesktop`).
- Conflict and upgrade dialogs may show source/version/default, never an
  absolute path, SID, package family, or the command that will run.
- Public `docs/user-manual/**` must match that policy. Agent Desktop products
  are installed from the Agent directory, not from a Settings command table.
  Optional Node/Homebrew notes in getting-started remain environment setup,
  not FyAgent Agent installers.

Examples:

```text
配置已保存。请在 Codex 中新建会话后检查模型。
无法确认当前配置。请重新打开页面并检查后再保存。
安装仍在进行。可稍后刷新安装状态。
```

### Empty and loading states

- State what is missing, not what internal query or assignment structure is
  unavailable.
- Provide the next useful action when one exists.
- Avoid showing the same loading sentence twice visually. A spinner's
  accessible label may match the visible sentence when needed for assistive
  technology.

### Concise secondary surfaces

Software-directory summaries describe supported capabilities, not lists of
unsupported features. Keep capability matrices and real failure/unknown/safety
messages at their operation points. First-use recommendations use one question,
three purpose choices and an explicit skip action; see
[First-use Guide](./first-use-guide.md).

The object name, meaningful state and actions are the default hierarchy across
all eight routes and their details/dialogs. A heading does not require a
subtitle. Add supporting text only for a non-obvious choice, consequence,
limitation or recovery step; do not explain an already-labelled control.

- In installed Skills/MCP details, show source/transport once in the header,
  configuration facts in one metadata section, and assignment state in the
  existing editable switches. Do not add a second read-only assignment card.
- Omit absent optional descriptions instead of filling every row with
  `暂无说明` / `暂无描述`. An unknown operational state is different: preserve
  unknown authentication, stale reads, missing files and unsupported actions.
- Ordinary document reads do not need an `已读取` badge. Missing, dirty,
  failed and stale states remain visible; never remove user-authored content
  (for example, non-empty legacy session `userAttestation.note` text remains
  preserved read-only inside collapsed `高级诊断` details rather than rendering
  a first-screen self-attestation banner).
- Omit an optional target subtitle when it exactly repeats the software heading;
  retain a different target/configuration name. A normal Health badge plus the
  fixed local-check limitation does not also need a paragraph restating success;
  non-ready causes and individual check facts remain visible.
- A removal button does not need its own `危险操作` introduction. Keep the
  named destructive action and its real impact/confirmation, including affected
  connections and files. Never infer a guaranteed backup from an optional result.
- Keep model costs, managed-account versus request-source distinctions,
  external trust steps, credential impact and cancellation limits at their
  action points. Concision is not permission to hide these in hover help.

For example, render `<EmptyState title="正在加载 Skills">` with its spinner,
not an additional `description="正在读取已安装的 Skills"`. For an error, retain
the specific safe cause/retry path rather than removing every description.
Use ordinary task-specific words; no rigid character quota, universal paragraph
ban, or punctuation-based test of authorship is part of this contract.

### Confirmation and safety copy

Codex and WorkBuddy saves show the affected software, permissions and billing
source in one plan preview before confirmation, even for notice-only plans.
Eligible saves retain local snapshots and the 10-second Undo Toast. Other
target-specific confirmation rules remain unchanged.
Single low-risk Skill/MCP toggles apply directly via ordinary save, while bulk
assignments (`预览所选 -> 确认执行` or matrix draft apply) preview the batch
selection before writing and record an undoable batch snapshot. Claude's Agent
card may offer the closed CLI installer and official login confirmation, and a
completed managed login states simply `账号已保存` without appending defensive
disclaimers. Where elevated-risk or conflict confirmation dialogs appear, state
the affected paths and action concisely in plain user language.

Do not explain opaque plan identity, digest validation, write adapters,
receipt stores, idempotency, or event replay in the product surface. Those
remain engineering contracts and tests.

### Tone and structure

- Prefer a direct verb and a concrete noun.
- Use the shortest sentence that preserves the decision-relevant facts.
- Avoid generic praise, inflated importance, motivational filler, and
  anthropomorphic claims.
- Avoid repeated rhetorical structures such as mission/vision/value triplets,
  “not X but Y” explanations, or mechanically symmetric lists unless the
  distinction itself helps the reader decide.
- Do not ban punctuation in isolation. An em dash, colon, or bold label is not
  a defect by itself; judge the sentence by clarity, specificity, and purpose.
- Do not describe a message as “real”, “authoritative”, “safe”, or “verified”
  unless the adjective changes what the user should do and the claim is backed
  by the actual contract.

## Public documentation

### Lead with current, concrete value

A README introduction should establish:

1. what the product is;
2. which current task it helps with;
3. the supported platform or maturity limit that affects adoption;
4. where to download it or learn the first workflow.

Do not make readers pass through slogans, a mission statement, a metaphor
definition, or a future product vision before seeing current behavior.

### Separate current capability from direction

- Put shipped behavior in a clearly named current-capabilities section.
- Keep future direction brief and explicitly non-shipped.
- Never convert an aspiration into a present-tense product claim.
- Preserve evidence boundaries for signing, notarization, platform support,
  tests, and release trust.

### Preserve exact technical and legal meaning

Plain language is not permission to remove facts needed for a command,
security decision, data migration, compatibility boundary, or license.

Do not stylistically rewrite:

- license text or attribution;
- historical release facts merely to make them sound newer;
- exact paths, commands, reason codes, or wire fields when a technical reader
  must use them;
- warnings whose precision prevents data loss or unsafe execution.

Rewrite the surrounding explanation so readers can find, understand, and act
on those facts.

## Translation rules

- Production Renderer remains hardcoded Chinese until an explicit i18n migration is
  approved.
- Chinese/English/Japanese manuals must preserve equivalent current capability
  and safety meaning when the affected topic exists in all three. There are
  no retained four-locale renderer bundles to synchronize or restore.
- Translations should preserve the same user decision, not mirror sentence
  structure word for word.
- Product names, commands, configuration keys, and serialized values remain
  unchanged unless their owning contract changes.

## Review checklist

Before merging user-visible text, verify:

- [ ] The heading or first sentence identifies the task, object or state without
      repeating it in a subtitle, summary card and control.
- [ ] Every technical term is one the target reader must recognize or use.
- [ ] Errors and uncertain states include a safe next step.
- [ ] Copy does not reveal an opaque token, event sequence, adapter, projection,
      baseline, internal state machine, or implementation proof mechanism.
- [ ] Installer/user-manual copy follows the Agent directory's admitted
      lifecycle actions, not a duplicated command table or raw install path.
- [ ] The text does not claim a capability, platform, signing state, or
      successful result beyond available evidence.
- [ ] A README/document section serves a reader task rather than explaining the
      author's framing or writing process.
- [ ] Affected manual translations remain consistent; no deleted locale runtime
      is described as a current feature.
- [ ] Relevant unit/browser assertions and the Renderer user-facing copy contract
      pass.

## Validation

Run the checks that cover the changed surface:

```bash
mise run lint
mise run typecheck
mise run test:unit
mise run test:browser
mise run build:renderer
mise run format:check
```

`tests/renderer/app/userFacingCopy.test.ts` checks forbidden jargon and retired
narration across `src/**`, including shared features and widgets. It also checks
Chinese string literals in `src-tauri/src/**` and `src-tauri/user-helper/src/**`
(excluding test-only code, comments and qualified internal logging calls) and
Markdown in `docs/user-manual/**`,
including the English and Japanese translations. Diagnostics identify the file,
line and matched fragment. Exceptions for legitimate vendor or domain terms
must match an exact path and full literal, not exempt a file. These checks do not
judge authorship or replace manual review of meaning, translations, READMEs
and other public docs. `featurePages.test.tsx` checks single-owner metadata,
actual switch state, paths and secrets. Browser
`responsive-density.spec.ts` and `scroll-ownership.spec.ts` check the compact
layout, readable body text, controls and document content across themes and
engines. These are regression guards, not substitutes for reviewing meaning or
native-platform acceptance.
