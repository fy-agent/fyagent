import { useRef, useState } from "react";
import type { WorkbenchMemoryPort } from "../../../shared/features/workbench-memory";
import type {
  WorkbenchMethodsPort,
  WorkbenchMethodUseRun,
} from "../../../shared/features/workbench-methods";
import { Button } from "../../../shared/ui/Button";
import { Dialog, ConfirmDialog } from "../../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../../shared/ui/dialogOrigin";
import { WorkbenchMethods } from "./WorkbenchMethods";

export function MethodsDialog({
  originRef,
  scope,
  port,
  memoryPort,
  draftSourceRequestId,
  draft,
  disabled,
  onApply,
}: {
  originRef?: DialogOriginRef;
  scope: string;
  port: WorkbenchMethodsPort;
  memoryPort?: WorkbenchMemoryPort;
  draftSourceRequestId?: string | null;
  draft: string;
  disabled: boolean;
  onApply: (run: WorkbenchMethodUseRun) => void;
}) {
  const [formalPreviewRef] = useState(() => ({
    current: null as HTMLButtonElement | null,
    revealOnReturn: true,
  }));
  const internalOriginRef = useRef<HTMLElement | null>(null);
  const origin = originRef ?? internalOriginRef;
  const [open, setOpen] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [discardOrigin, setDiscardOrigin] = useState<DialogOriginRef>(() => ({
    current: null,
    revealOnReturn: true,
  }));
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
      <Button
        dialogOriginRef={origin}
        disabled={disabled}
        onClick={() => setOpen(true)}
      >
        工作方法与指令
      </Button>
      <Dialog
        open={open}
        size="wide"
        originRef={origin}
        title="工作方法与指令"
        onOpenChange={(next) => {
          if (!next) {
            if (dirty) {
              const focused = document.activeElement;
              setDiscardOrigin({
                revealOnReturn: true,
                current:
                  focused instanceof HTMLElement &&
                  focused.closest('[role="dialog"]')
                    ? focused
                    : null,
              });
              setDiscard(true);
            } else close();
          }
        }}
      >
        {open && (
          <WorkbenchMethods
            formalPreviewRef={formalPreviewRef}
            scope={scope}
            port={port}
            memoryPort={memoryPort}
            draftSourceRequestId={draftSourceRequestId}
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
        originRef={discardOrigin}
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
        onCancel={() => setReplacement(null)}
        onConfirm={() => {
          if (replacement && draft === replacement.before)
            apply(replacement.run);
          else setReplacement(null);
        }}
      />
    </>
  );
}
