import { lazy, Suspense, useRef, type RefObject } from "react";
import { Button } from "../../ui/Button";
import { Spinner } from "../../ui/primitives";
import { useDialogState } from "../../ui/useDialogState";
import { usePersistentVisibility } from "../../ui/PersistentSurface";
import type { ConfigPackFormFill } from "../config-pack";

const ConfigPackDialog = lazy(() =>
  import("./ConfigPackDialog").then((m) => ({ default: m.ConfigPackDialog })),
);

export function ConfigPackButton({
  onFillModelForm,
  open: controlledOpen,
  onOpenChange,
  originRef,
  hideTrigger = false,
}: {
  onFillModelForm?: ConfigPackFormFill;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  originRef?: RefObject<HTMLElement | null>;
  hideTrigger?: boolean;
}) {
  const [uncontrolledOpen, setUncontrolledOpen, session] =
    useDialogState<boolean>();
  const internalOrigin = useRef<HTMLElement | null>(null);
  const visible = usePersistentVisibility();
  const isControlled = controlledOpen !== undefined;
  const isOpen = isControlled ? controlledOpen : Boolean(uncontrolledOpen);
  const resolvedOrigin = originRef ?? internalOrigin;
  const setOpen = (next: boolean) => {
    if (isControlled) {
      onOpenChange?.(next);
    } else {
      setUncontrolledOpen(next ? true : null);
    }
  };
  return (
    <>
      {!hideTrigger ? (
        <Button dialogOriginRef={resolvedOrigin} onClick={() => setOpen(true)}>
          导入 / 导出连接
        </Button>
      ) : null}
      {isOpen && visible && (
        <Suspense fallback={<Spinner label="正在打开配置迁移" />}>
          <ConfigPackDialog
            key={isControlled ? "controlled" : session}
            open={isOpen}
            originRef={resolvedOrigin}
            onFillModelForm={onFillModelForm}
            onClose={() => setOpen(false)}
          />
        </Suspense>
      )}
    </>
  );
}
