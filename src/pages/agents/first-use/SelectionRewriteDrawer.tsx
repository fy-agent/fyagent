import { useEffect, useMemo, useRef } from "react";

import { useFeatures } from "../../../shared/features/provider";
import type { SelectionRewritePort } from "../../../shared/features/workbench-task";
import { Button } from "../../../shared/ui/Button";
import { Dialog } from "../../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../../shared/ui/dialogOrigin";
import { usePersistentVisibility } from "../../../shared/ui/PersistentSurface";
import { SelectionRewritePanel } from "../selection-rewrite";

export interface SelectionRewriteDrawerProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  originRef: DialogOriginRef | undefined;
}

async function copyResultExplicitly(text: string): Promise<void> {
  if (
    typeof navigator === "undefined" ||
    typeof navigator.clipboard?.writeText !== "function"
  ) {
    throw new Error("clipboard_unavailable");
  }
  await navigator.clipboard.writeText(text);
}

/**
 * Independent local selection-rewrite editor hosted in a slide-over drawer.
 * Opened only on explicit user click, never inherits first-use draft text,
 * never reads system selection or clipboard, and closes on route hide.
 */
export function SelectionRewriteDrawer({
  open,
  onOpenChange,
  originRef,
}: SelectionRewriteDrawerProps) {
  const { ports } = useFeatures();
  const visible = usePersistentVisibility();
  const nativePortRef = useRef(ports.workbenchTask.selectionRewrite);

  useEffect(() => {
    nativePortRef.current = ports.workbenchTask.selectionRewrite;
  }, [ports.workbenchTask.selectionRewrite]);

  useEffect(() => {
    if (!visible && open) {
      onOpenChange(false);
    }
  }, [onOpenChange, open, visible]);

  const rewritePort = useMemo<SelectionRewritePort>(
    () => ({
      read: () => nativePortRef.current.read(),
      save: (request) => nativePortRef.current.save(request),
      prepare: (request) => nativePortRef.current.prepare(request),
      generate: (request) => nativePortRef.current.generate(request),
      replace: (request) => nativePortRef.current.replace(request),
      undo: (request) => nativePortRef.current.undo(request),
      copy: copyResultExplicitly,
    }),
    [],
  );

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title="划词改写"
      description="独立正文编辑器：仅处理你在此处输入并选中的文字，不会自动带入首开草稿，也不会读取系统选区。"
      presentation="drawer"
      size="comfortable"
      originRef={originRef}
      actions={
        <div className="fy-first-use-dialog-actions">
          <Button onClick={() => onOpenChange(false)}>关闭</Button>
        </div>
      }
    >
      <SelectionRewritePanel port={rewritePort} active={open && visible} />
    </Dialog>
  );
}
