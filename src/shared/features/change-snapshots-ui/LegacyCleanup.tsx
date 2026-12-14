import { useId, useLayoutEffect, useRef, useState } from "react";
import { Button } from "../../ui/Button";
import type { LegacyCleanupPreview } from "../change-snapshots";
import { useFeatures } from "../provider";

export function LegacyCleanup({
  disabled,
  onChange,
}: {
  disabled: boolean;
  onChange: () => void;
}) {
  const {
    ports: { changeSnapshots },
  } = useFeatures();
  const [preview, setPreview] = useState<LegacyCleanupPreview | null>(null);
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(false);
  const running = useRef(false);
  const warningId = useId();
  const scopeId = useId();
  const safeAction = useRef<HTMLButtonElement>(null);
  const returnFocus = useRef(false);

  useLayoutEffect(() => {
    if (busy || !returnFocus.current) return;
    returnFocus.current = false;
    // The dialog takes focus when the pending action disappears. Respect
    // any control the user has selected in the meantime.
    const active = document.activeElement;
    const action = safeAction.current;
    if (
      !action ||
      (active !== document.body &&
        active !== action &&
        active !== action.closest('[role="dialog"]'))
    )
      return;
    action.focus();
    // Include the warning or outcome if it fits, without hiding the control.
    const area = action.closest("section");
    const pane = area?.closest(".fy-control-dialog-content");
    if (
      (preview || notice) &&
      area &&
      pane &&
      area.offsetHeight <= pane.clientHeight
    )
      area.scrollIntoView?.({ block: "nearest" });
  }, [busy, preview, notice]);

  const run = async (confirmation: LegacyCleanupPreview | null) => {
    if (running.current || disabled) return;
    running.current = true;
    setBusy(true);
    setNotice("");
    setPreview(null);
    try {
      if (!confirmation) {
        const result = await changeSnapshots.previewLegacyCleanup();
        if (result.pendingCleanup || result.legacySnapshots > 0)
          setPreview(result);
        else setNotice("本机没有需要清理的旧版记录。");
        return;
      }
      const receipt = await changeSnapshots.confirmLegacyCleanup(
        confirmation.previewId,
      );
      switch (receipt.status) {
        case "cleaned":
          setNotice(
            `本机已清理 ${receipt.removedSnapshots} 条旧版记录。你已自行导出的副本未改动。`,
          );
          break;
        case "empty":
          setNotice("本机没有需要清理的旧版记录。");
          break;
        case "pending":
          setNotice("本机清理尚未完成，请重新检查并继续。");
          break;
        case "stale":
          setNotice("记录已变化或确认已过期，请重新检查。");
          break;
      }
    } catch {
      setNotice(
        confirmation
          ? "清理结果待核对，请重新检查。"
          : "暂时无法读取本机记录，请稍后重试。",
      );
    } finally {
      returnFocus.current = true;
      running.current = false;
      setBusy(false);
      if (confirmation) onChange();
    }
  };
  return (
    <section className="fy-legacy-cleanup" aria-label="本机旧版记录">
      {preview ? (
        <>
          <p id={scopeId}>
            {preview.pendingCleanup ? "清理尚未完成。" : "涉及"}{" "}
            {preview.legacySnapshots} 条旧版记录、{preview.affectedFiles}{" "}
            个文件，约 {Math.ceil(preview.bytes / 1024)} KB。
          </p>
          <p id={warningId}>
            仅清理本机旧记录，当前配置不变。记录可能含敏感信息，清理后无法再用来撤销。无法清理已自行导出的副本。
          </p>
          <Button
            ref={safeAction}
            aria-describedby={`${scopeId} ${warningId}`}
            onClick={() => {
              returnFocus.current = true;
              setPreview(null);
            }}
          >
            取消
          </Button>{" "}
          <Button
            aria-describedby={`${scopeId} ${warningId}`}
            className="fy-control-button-danger"
            disabled={disabled || busy}
            onClick={() => void run(preview)}
          >
            {preview.pendingCleanup ? "继续清理" : "确认清理"}
          </Button>
        </>
      ) : (
        <Button
          ref={safeAction}
          disabled={disabled || busy}
          onClick={() => void run(null)}
        >
          {busy ? "处理中…" : "检查旧版记录"}
        </Button>
      )}
      {notice ? <p role="status">{notice}</p> : null}
    </section>
  );
}
