import type { useTaskContext } from "./useTaskContext";
import { TaskToolPicker } from "./TaskToolPicker";
import { Checkbox, InlineNotice, Spinner } from "../../../shared/ui/primitives";
import { Button } from "../../../shared/ui/Button";

type State = NonNullable<ReturnType<typeof useTaskContext>>;

function formatBudgetPercent(estimatedTokens: number, limit: number): string {
  if (
    !Number.isSafeInteger(estimatedTokens) ||
    !Number.isSafeInteger(limit) ||
    estimatedTokens <= 0 ||
    limit <= 0
  ) {
    return "";
  }
  return `（${(BigInt(estimatedTokens) * 100n) / BigInt(limit)}%）`;
}

export function TaskContextInspector({
  state,
  onRedact,
}: {
  state: State;
  onRedact: (text: string) => void;
}) {
  const { preview, edit, setEdit } = state;
  if (preview === undefined) return <Spinner label="正在检查要发送的内容" />;
  if (preview === null)
    return (
      <InlineNotice tone="warning">
        暂时无法核对本次内容，发送已暂停。
        <Button onClick={() => setEdit({ ...edit })}>重新检查</Button>
        {edit.toolIds.length > 0 && (
          <Button onClick={() => setEdit({ ...edit, toolIds: [] })}>
            清除工具选择并重新检查
          </Button>
        )}
      </InlineNotice>
    );
  const toolBudget = preview.toolBudget;
  const showToolBudgetWarning = toolBudget?.status === "warning";
  const showToolBudgetBlocked = toolBudget?.status === "requires_confirmation";
  const showTooLarge = Boolean(preview.tooLarge) && !showToolBudgetBlocked;
  return (
    <section aria-label="本次发送内容" className="fy-task-context">
      <p>
        预计约 {preview.estimatedTokens} 个 Token，按文本字节粗估。
        {preview.toolTokens === 0
          ? "本次不附带工具说明。"
          : "工具说明约 " + preview.toolTokens + " 个 Token。"}
      </p>
      {showToolBudgetWarning && toolBudget && (
        <InlineNotice tone="warning">
          工具说明已占项目预算 {toolBudget.estimatedTokens} / {toolBudget.limit}{" "}
          个 Token
          {formatBudgetPercent(toolBudget.estimatedTokens, toolBudget.limit)}
          ，接近上限；可在下方取消不需要的工具说明。
        </InlineNotice>
      )}
      {showToolBudgetBlocked && toolBudget && (
        <InlineNotice tone="warning">
          工具说明已
          {toolBudget.estimatedTokens > toolBudget.limit ? "超出" : "达到"}
          项目预算上限，当前 {toolBudget.estimatedTokens} / {toolBudget.limit}{" "}
          个 Token
          {formatBudgetPercent(toolBudget.estimatedTokens, toolBudget.limit)}
          ，已暂停发送；请先取消部分工具说明后再发送。
        </InlineNotice>
      )}
      {showTooLarge && (
        <InlineNotice tone="warning">
          {preview.toolTokens > 0
            ? "本次内容过长，请取消部分记忆、工具说明或返回缩短草稿。"
            : "本次内容过长，请取消部分记忆或返回缩短草稿。"}
        </InlineNotice>
      )}
      {preview.sensitive && (
        <InlineNotice tone="warning">
          草稿中可能含有密钥或密码，已暂停发送。
          {preview.redactedPrompt !== null ? (
            <Button onClick={() => onRedact(preview.redactedPrompt!)}>
              移除敏感行并返回草稿
            </Button>
          ) : (
            "请返回草稿删除敏感信息。"
          )}
        </InlineNotice>
      )}
      {preview.memories.length > 0 && (
        <fieldset>
          <legend>本次附带的记忆</legend>
          {preview.memories.map((m) => {
            const preferred =
              !!m.ruleKey &&
              edit.preferProject.includes(m.ruleKey) &&
              m.scope === "personal" &&
              !m.selected;
            const checked = !edit.excludedIds.includes(m.id) && !preferred;
            const label =
              m.scope === "project"
                ? "项目"
                : m.scope === "personal"
                  ? "个人"
                  : "团队";
            return (
              <label key={m.id}>
                <Checkbox
                  checked={checked}
                  disabled={m.required || preferred}
                  onCheckedChange={(include) =>
                    setEdit({
                      ...edit,
                      preferProject: [],
                      excludedIds: include
                        ? edit.excludedIds.filter((id) => id !== m.id)
                        : [...edit.excludedIds, m.id],
                    })
                  }
                />
                <span>
                  {label}
                  {m.required ? "（必须遵守）" : ""} · {m.text}
                </span>
              </label>
            );
          })}
        </fieldset>
      )}
      {preview.conflicts.map((key) => {
        const canPrefer =
          preview.memories.some(
            (m) => m.ruleKey === key && m.scope === "personal",
          ) &&
          preview.memories.some(
            (m) => m.ruleKey === key && m.scope === "project",
          );
        return (
          <InlineNotice key={key} tone="warning">
            「{key}」的要求不一致，请取消冲突的可选项。
            {canPrefer && (
              <Button
                onClick={() =>
                  setEdit({
                    ...edit,
                    preferProject: [...edit.preferProject, key],
                  })
                }
              >
                以项目为准
              </Button>
            )}
          </InlineNotice>
        );
      })}
      {edit.preferProject.length > 0 && (
        <Button onClick={() => setEdit({ ...edit, preferProject: [] })}>
          重新选择偏好
        </Button>
      )}
      {preview.memories.some(
        (m) => m.sensitive && !edit.excludedIds.includes(m.id),
      ) && (
        <InlineNotice tone="warning">
          记忆中可能含有敏感信息。请取消附带或先修改记忆。
        </InlineNotice>
      )}
      {preview.memories.length > 0 && (
        <p>本次选择只影响这次发送。外部软件仍可能自行读取本机规则文件。</p>
      )}
      {preview.availableTools && preview.availableTools.length > 0 && (
        <TaskToolPicker
          tools={preview.availableTools}
          onChange={(ids) => setEdit({ ...edit, toolIds: [...new Set(ids)] })}
        />
      )}
    </section>
  );
}
