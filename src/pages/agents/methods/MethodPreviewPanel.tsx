import { useId } from "react";

import type {
  WorkbenchMethodPreview,
  WorkbenchMethodRevision,
} from "../../../shared/features/workbench-methods";
import { Button } from "../../../shared/ui/Button";
import { Badge, InlineNotice, Input } from "../../../shared/ui/primitives";

export interface MethodPreviewPanelProps {
  formalPreviewRef?: React.RefObject<HTMLButtonElement>;
  revision: WorkbenchMethodRevision;
  values: Record<string, string>;
  disabled: boolean;
  formalDisabled: boolean;
  validationError: string;
  activePreview: WorkbenchMethodPreview | null;
  onValueChange: (key: string, value: string) => void;
  onPreview: (sample: boolean) => void;
  onUsePreview: () => void;
}

export function MethodPreviewPanel({
  formalPreviewRef,
  revision,
  values,
  disabled,
  formalDisabled,
  validationError,
  activePreview,
  onValueChange,
  onPreview,
  onUsePreview,
}: MethodPreviewPanelProps) {
  const idPrefix = useId();
  const { inputs } = revision.content;
  const canSendToWorkbench =
    !disabled &&
    !formalDisabled &&
    activePreview !== null &&
    !activePreview.sample &&
    !activePreview.requiresRebind &&
    activePreview.runToken !== null;

  return (
    <section className="fy-methods-card" aria-label="试算与使用">
      <div className="fy-methods-section-head">
        <h3>试算与使用（v{String(revision.revision)}）</h3>
        {revision.requiresRebind && <Badge tone="warning">需重新绑定</Badge>}
      </div>

      {revision.requiresRebind && (
        <InlineNotice tone="warning">
          {revision.content.kind === "method" &&
          revision.content.contextRefs.length > 0
            ? `已绑定 ${String(revision.content.contextRefs.length)} 条本机资料，但该版本可能仍有未授权能力；重新绑定完成前仅支持样例试算，不可正式带到工作台。`
            : "该版本来自历史回退或外部导入且含原引用要求，重新绑定前仅支持样例试算，不可正式带到工作台。"}
        </InlineNotice>
      )}

      {inputs.length > 0 ? (
        <div className="fy-methods-vars">
          {inputs.map((key) => {
            const inputId = `${idPrefix}-var-${key}`;
            return (
              <div className="fy-methods-field" key={key}>
                <label htmlFor={inputId}>{`变量 ${key}`}</label>
                <Input
                  id={inputId}
                  value={values[key] ?? ""}
                  disabled={disabled}
                  autoComplete="off"
                  placeholder={`填入 ${key}`}
                  onChange={(event) => onValueChange(key, event.target.value)}
                />
              </div>
            );
          })}
        </div>
      ) : (
        <p className="fy-methods-muted">当前版本无需填写变量，可直接预览。</p>
      )}

      {validationError && (
        <InlineNotice tone="error">{validationError}</InlineNotice>
      )}

      <div className="fy-methods-actions">
        <Button disabled={disabled} onClick={() => onPreview(true)}>
          样例预览
        </Button>
        <Button
          className="fy-control-button-primary"
          disabled={disabled || formalDisabled || revision.requiresRebind}
          ref={formalPreviewRef}
          onClick={() => onPreview(false)}
        >
          正式预览
        </Button>
      </div>

      {activePreview && (
        <section className="fy-methods-preview-box" aria-label="预览结果">
          <div className="fy-methods-section-head">
            <strong>{activePreview.sample ? "样例预览" : "正式预览"}</strong>
            <Badge tone={activePreview.sample ? "neutral" : "accent"}>
              {activePreview.sample ? "仅预览" : "待带入工作台"}
            </Badge>
          </div>
          <pre className="fy-methods-pre">{activePreview.text}</pre>
          {activePreview.sample ? (
            <p className="fy-methods-muted">
              当前为样例预览，仅用于检查展开效果，不会发送到工作台或联网运行。
            </p>
          ) : activePreview.requiresRebind ||
            activePreview.runToken === null ? (
            <p className="fy-methods-muted">
              当前版本暂不可正式带到工作台，仅可查看预览文本。
            </p>
          ) : (
            <div className="fy-methods-handoff">
              <p className="fy-methods-muted">
                核对内容无误后点击下方按钮，将作为草稿带到工作台，不会自动联网或标记完成。
              </p>
              <Button
                className="fy-control-button-primary"
                disabled={!canSendToWorkbench}
                onClick={onUsePreview}
              >
                带到工作台
              </Button>
            </div>
          )}
        </section>
      )}
    </section>
  );
}
