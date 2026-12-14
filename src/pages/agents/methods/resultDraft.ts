import {
  extractWorkbenchMethodsErrorCode,
  isNonNilLowercaseUuid,
  type MethodContent,
  type WorkbenchMethodsPort,
} from "../../../shared/features/workbench-methods";
import { createNewDraft, type MethodEditorDraft } from "./draft";

export const RESULT_DRAFT_BUTTON_LABEL = "从刚确认的成果起草";
export const RESULT_DRAFT_LOADING_LABEL = "正在根据刚确认的成果生成草稿…";
export const RESULT_DRAFT_EDITOR_NOTICE =
  "已根据刚确认的成果生成草稿，不会带入原始资料、授权或历史。请核对步骤、检查项与变量后再保存为新方法。";
export const RESULT_DRAFT_TIMEOUT_NOTICE =
  "生成草稿等待时间较长，请重试或手动新建工作方法。";

export function resolveEligibleResultDraftId(
  requestId: string | null | undefined,
  port: WorkbenchMethodsPort,
): string | null {
  if (typeof port.draftFromResult !== "function") {
    return null;
  }
  return isNonNilLowercaseUuid(requestId) ? requestId : null;
}

export function createResultDraftPair(
  content: MethodContent,
  id: string,
): {
  readonly draft: MethodEditorDraft;
  readonly baseline: MethodEditorDraft;
} {
  const baseline = createNewDraft("method", id);
  const draft: MethodEditorDraft = {
    ...baseline,
    title: content.title,
    steps: [...content.steps],
    checklist: [...content.checklist],
    preservedContextRefs: [],
    preservedCapabilityLockRefs: [],
    fromConfirmedResult: true,
  };
  return { draft, baseline };
}

export function formatResultDraftError(error: unknown): string {
  const code = extractWorkbenchMethodsErrorCode(error) ?? "unavailable";
  switch (code) {
    case "not_found":
      return "未找到刚确认的任务记录，无法生成方法草稿。可手动新建工作方法。";
    case "expired":
      return "刚确认的任务记录已过期，无法生成方法草稿。可手动新建工作方法。";
    case "stale":
      return "任务或项目状态已更新，无法从旧成果生成草稿。请重试或手动新建。";
    case "unsafe":
    case "sensitive_content":
      return "检测到疑似敏感信息，已拦截草稿生成。请手动新建工作方法。";
    case "too_long":
      return "生成的方法草稿超出长度限制，无法导入编辑器。可手动新建并精简步骤。";
    case "invalid":
    case "unsafe_input":
      return "刚确认的任务记录不符合起草条件，请手动新建工作方法。";
    case "invalid_result":
      return "返回的方法草稿不完整或不符合安全要求，已拦截，请重试或手动新建。";
    default:
      return "暂时无法从刚确认的成果生成草稿，请稍后重试或手动新建。";
  }
}

/** scrollIntoView also moves the modal frame and hides the close button. */
export function focusDraftControl(control: HTMLElement) {
  control.focus({ preventScroll: true });
  const body = control.closest<HTMLElement>(".fy-control-dialog-content");
  if (!body) {
    control.scrollIntoView?.({ block: "nearest" });
    return;
  }
  const frame = body.closest<HTMLElement>(".fy-dialog-foreground");
  if (frame?.scrollTop) frame.scrollTop = 0;
  const box = control.getBoundingClientRect();
  const view = body.getBoundingClientRect();
  const bottom = Math.min(
    view.bottom,
    frame?.getBoundingClientRect().bottom ?? view.bottom,
  );
  if (box.top >= view.top + 4 && box.bottom <= bottom - 4) return;
  // Leave room above inputs for the label. Larger alerts start at the top.
  const offset = Math.max(0, (bottom - view.top - box.height) / 2);
  body.scrollTop += box.top - view.top - offset;
}
