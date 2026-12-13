import {
  WORKBENCH_METHODS_MAX_BYTES,
  WORKBENCH_METHODS_MAX_ITEMS,
  WORKBENCH_METHODS_MAX_SHORTCUT_TAG_CHARS,
  WORKBENCH_METHODS_MAX_TITLE_CHARS,
  buildMethodBody,
  containsSuspectedSensitiveContent,
  countUnicodeChars,
  sanitizeWorkbenchMethodChange,
  scanMethodPlaceholders,
  utf8ByteLength,
  type InstructionContent,
  type MethodContent,
  type WorkbenchMethodChange,
  type WorkbenchMethodContent,
  type WorkbenchMethodItem,
  type WorkbenchMethodKind,
} from "../../../shared/features/workbench-methods";

export interface MethodEditorDraft {
  readonly mode: "create" | "edit";
  readonly id: string;
  readonly expectedRevision: number;
  readonly kind: WorkbenchMethodKind;
  readonly title: string;
  readonly steps: string[];
  readonly checklist: string[];
  readonly template: string;
  readonly shortcutTag: string;
  /** Read-only server-owned refs for existing methods; always [] for new plain-text methods. */
  readonly preservedContextRefs: readonly string[];
  readonly preservedCapabilityLockRefs: readonly string[];
  /** Marks a new draft prefilled from a confirmed native result until saved or cancelled. */
  readonly fromConfirmedResult?: boolean;
}

export function createNewDraft(
  kind: WorkbenchMethodKind,
  id: string,
): MethodEditorDraft {
  return {
    mode: "create",
    id,
    expectedRevision: 0,
    kind,
    title: "",
    steps: [""],
    checklist: [""],
    template: "",
    shortcutTag: "",
    preservedContextRefs: [],
    preservedCapabilityLockRefs: [],
  };
}

export function createEditDraft(item: WorkbenchMethodItem): MethodEditorDraft {
  const latest = item.revisions[item.revisions.length - 1];
  const content = latest?.content;
  if (!content || content.kind === "instruction") {
    return {
      mode: "edit",
      id: item.id,
      expectedRevision: item.currentRevision,
      kind: "instruction",
      title: content?.title ?? "",
      steps: [""],
      checklist: [""],
      template: content?.kind === "instruction" ? content.template : "",
      shortcutTag:
        content?.kind === "instruction" ? (content.shortcutTag ?? "") : "",
      preservedContextRefs: [],
      preservedCapabilityLockRefs: [],
    };
  }
  return {
    mode: "edit",
    id: item.id,
    expectedRevision: item.currentRevision,
    kind: "method",
    title: content.title,
    steps: [...content.steps],
    checklist: [...content.checklist],
    template: "",
    shortcutTag: "",
    preservedContextRefs: [...content.contextRefs],
    preservedCapabilityLockRefs: [...content.capabilityLockRefs],
  };
}

export function isDraftDirty(
  draft: MethodEditorDraft | null,
  baseline: MethodEditorDraft | null,
): boolean {
  if (!draft || !baseline) return false;
  if (draft.fromConfirmedResult && !baseline.fromConfirmedResult) {
    return true;
  }
  if (
    draft.kind !== baseline.kind ||
    draft.title !== baseline.title ||
    draft.template !== baseline.template ||
    draft.shortcutTag !== baseline.shortcutTag ||
    draft.steps.length !== baseline.steps.length ||
    draft.checklist.length !== baseline.checklist.length
  ) {
    return true;
  }
  for (let i = 0; i < draft.steps.length; i += 1) {
    if (draft.steps[i] !== baseline.steps[i]) return true;
  }
  for (let i = 0; i < draft.checklist.length; i += 1) {
    if (draft.checklist[i] !== baseline.checklist[i]) return true;
  }
  return false;
}

export type PlaceholderInspection =
  | { readonly ok: true; readonly inputs: string[] }
  | { readonly ok: false; readonly message: string };

export function inspectDraftPlaceholders(
  draft: MethodEditorDraft,
): PlaceholderInspection {
  const sampleBody =
    draft.kind === "instruction"
      ? draft.template
      : [
          draft.title,
          ...draft.steps.map((step, i) => `${String(i + 1)}. ${step}`),
          "",
          "完成检查",
          ...draft.checklist.map((item) => `- ${item}`),
        ].join("\n");
  const scanned = scanMethodPlaceholders(sampleBody);
  if (!scanned.ok) {
    return {
      ok: false,
      message:
        scanned.error === "too_long"
          ? `变量数量不能超过 ${String(WORKBENCH_METHODS_MAX_ITEMS)} 个。`
          : "变量格式有误，请使用 {{日期}} 形式，名称仅支持中文、字母、数字、下划线和连字符。",
    };
  }
  return { ok: true, inputs: scanned.value };
}

export type DraftBuildResult =
  | { readonly ok: true; readonly change: WorkbenchMethodChange }
  | { readonly ok: false; readonly message: string };

export function buildChangeFromDraft(
  draft: MethodEditorDraft,
): DraftBuildResult {
  const title = draft.title.trim();
  if (!title) {
    return { ok: false, message: "请先填写标题。" };
  }
  if (countUnicodeChars(title) > WORKBENCH_METHODS_MAX_TITLE_CHARS) {
    return {
      ok: false,
      message: `标题不能超过 ${String(WORKBENCH_METHODS_MAX_TITLE_CHARS)} 个字符。`,
    };
  }
  if (containsSuspectedSensitiveContent(title)) {
    return {
      ok: false,
      message: "标题包含疑似敏感信息，请移除密钥、口令或隐私资料后再保存。",
    };
  }

  const placeholders = inspectDraftPlaceholders(draft);
  if (!placeholders.ok) {
    return { ok: false, message: placeholders.message };
  }

  let content: WorkbenchMethodContent;

  if (draft.kind === "method") {
    const steps = draft.steps.map((line) => line.trim()).filter(Boolean);
    const checklist = draft.checklist
      .map((line) => line.trim())
      .filter(Boolean);
    if (steps.length === 0) {
      return { ok: false, message: "请至少填写一条执行步骤。" };
    }
    if (steps.length > WORKBENCH_METHODS_MAX_ITEMS) {
      return {
        ok: false,
        message: `执行步骤不能超过 ${String(WORKBENCH_METHODS_MAX_ITEMS)} 条。`,
      };
    }
    if (checklist.length === 0) {
      return { ok: false, message: "请至少填写一条完成检查项。" };
    }
    if (checklist.length > WORKBENCH_METHODS_MAX_ITEMS) {
      return {
        ok: false,
        message: `完成检查项不能超过 ${String(WORKBENCH_METHODS_MAX_ITEMS)} 条。`,
      };
    }
    for (const line of [...steps, ...checklist]) {
      if (containsSuspectedSensitiveContent(line)) {
        return {
          ok: false,
          message: "步骤或检查项包含疑似敏感信息，请移除后再保存。",
        };
      }
    }
    const methodContent: MethodContent = {
      kind: "method",
      title,
      inputs: placeholders.inputs,
      steps,
      checklist,
      contextRefs:
        draft.mode === "create" ? [] : [...draft.preservedContextRefs],
      capabilityLockRefs:
        draft.mode === "create" ? [] : [...draft.preservedCapabilityLockRefs],
    };
    content = methodContent;
  } else {
    const template = draft.template;
    if (!template.trim()) {
      return { ok: false, message: "请填写指令正文。" };
    }
    if (containsSuspectedSensitiveContent(template)) {
      return {
        ok: false,
        message:
          "指令正文包含疑似敏感信息，请移除密钥、口令或隐私资料后再保存。",
      };
    }
    const trimmedTag = draft.shortcutTag.trim();
    if (
      trimmedTag.length > 0 &&
      countUnicodeChars(trimmedTag) > WORKBENCH_METHODS_MAX_SHORTCUT_TAG_CHARS
    ) {
      return {
        ok: false,
        message: `快捷标签不能超过 ${String(WORKBENCH_METHODS_MAX_SHORTCUT_TAG_CHARS)} 个字符。`,
      };
    }
    if (
      trimmedTag.length > 0 &&
      containsSuspectedSensitiveContent(trimmedTag)
    ) {
      return {
        ok: false,
        message: "快捷标签包含疑似敏感信息，请移除后再保存。",
      };
    }
    const instructionContent: InstructionContent = {
      kind: "instruction",
      title,
      inputs: placeholders.inputs,
      template,
      shortcutTag: trimmedTag.length > 0 ? trimmedTag : null,
    };
    content = instructionContent;
  }

  const bodyBytes = utf8ByteLength(buildMethodBody(content));
  if (bodyBytes > WORKBENCH_METHODS_MAX_BYTES) {
    return {
      ok: false,
      message: "正文总长度超出限制，请精简后再保存。",
    };
  }

  const sanitized = sanitizeWorkbenchMethodChange({
    op: "save",
    id: draft.id,
    expectedRevision: draft.expectedRevision,
    content,
  });
  if (!sanitized.ok) {
    if (sanitized.error === "unsafe") {
      return {
        ok: false,
        message: "内容包含疑似敏感信息，请移除密钥、口令或隐私资料后再保存。",
      };
    }
    if (sanitized.error === "too_long") {
      return { ok: false, message: "内容超出长度限制，请精简后再保存。" };
    }
    return {
      ok: false,
      message: "内容包含不支持的字符或格式，请检查后重试。",
    };
  }

  return { ok: true, change: sanitized.value };
}
