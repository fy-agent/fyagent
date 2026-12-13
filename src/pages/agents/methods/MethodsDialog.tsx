import { useRef, useState } from "react";
import type {
  WorkbenchMethodsPort,
  WorkbenchMethodUseRun,
} from "../../../shared/features/workbench-methods";
import { Button } from "../../../shared/ui/Button";
import { Dialog, ConfirmDialog } from "../../../shared/ui/Dialog";
import { WorkbenchMethods } from "./WorkbenchMethods";

export function MethodsDialog({
  scope,
  port,
  draft,
  disabled,
  onApply,
}: {
  scope: string;
  port: WorkbenchMethodsPort;
  draft: string;
  disabled: boolean;
  onApply: (run: WorkbenchMethodUseRun) => void;
}) {
  const formalPreviewRef = useRef<HTMLButtonElement>(null);
  const origin = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [discard, setDiscard] = useState(false);
  const [replacement, setReplacement] = useState<{
    before: string;
    run: WorkbenchMethodUseRun;
  } | null>(null);
  const close = () => {
    setOpen(false);
    setDiscard(false);
    setDirty(false);
    setReplacement(null);
  };
  const apply = (run: WorkbenchMethodUseRun) => {
    if (disabled || dirty) return;
    onApply(run);
    close();
  };
  return (
    <>
      <Button ref={origin} disabled={disabled} onClick={() => setOpen(true)}>
        工作方法与指令
      </Button>
      <Dialog
        open={open}
        size="wide"
        originRef={origin}
        title="工作方法与指令"
        onOpenChange={(next) => {
          if (!next) {
            if (dirty) setDiscard(true);
            else close();
          }
        }}
      >
        {open && (
          <WorkbenchMethods
            formalPreviewRef={formalPreviewRef}
            scope={scope}
            port={port}
            active={!disabled && !discard}
            onDirtyChange={setDirty}
            onUse={(run) => {
              if (draft.length && draft !== run.text)
                setReplacement({ before: draft, run });
              else apply(run);
            }}
          />
        )}
      </Dialog>
      <ConfirmDialog
        open={discard}
        originRef={origin}
        title="放弃这次编辑？"
        description="关闭后会丢失尚未保存的修改，已有版本会保留。"
        confirmLabel="放弃修改"
        onConfirm={close}
        onCancel={() => setDiscard(false)}
      />
      <ConfirmDialog
        open={!!replacement}
        originRef={formalPreviewRef}
        title="替换当前任务草稿？"
        description="现有正文会被刚才预览的内容替换。确认发送前，内容只留在本机。"
        confirmLabel="替换草稿"
        onCancel={() => {
          // The parent may have scrolled down to the generated draft. Only
          // reveal the trigger if Dialog actually restores focus there.
          const trigger = formalPreviewRef.current;
          trigger?.addEventListener(
            "focus",
            () =>
              trigger.scrollIntoView?.({ block: "nearest", inline: "nearest" }),
            { once: true },
          );
          setReplacement(null);
        }}
        onConfirm={() => {
          if (replacement && draft === replacement.before)
            apply(replacement.run);
          else setReplacement(null);
        }}
      />
    </>
  );
}
