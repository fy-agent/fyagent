import { useRef, useState } from "react";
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
            `本机已清理 ${receipt.removedSnapshots} 条旧版记录。其他备份未改动。`,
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
      running.current = false;
      setBusy(false);
      if (confirmation) onChange();
    }
  };
  return (
    <section aria-label="本机旧版记录">
      {preview ? (
        <>
          <p>
            {preview.pendingCleanup ? "上次清理尚未完成。" : ""}涉及{" "}
            {preview.legacySnapshots} 条旧版记录、{preview.affectedFiles}{" "}
            个文件，约 {Math.ceil(preview.bytes / 1024)} KB。
          </p>
          <p>
            这些记录可能含有敏感信息。清理后无法再用它们撤销更改。当前配置和其他备份保持不变。
          </p>
          <Button onClick={() => setPreview(null)}>取消</Button>{" "}
          <Button
            className="fy-control-button-danger"
            disabled={disabled || busy}
            onClick={() => void run(preview)}
          >
            {preview.pendingCleanup ? "继续清理" : "确认清理"}
          </Button>
        </>
      ) : (
        <Button disabled={disabled || busy} onClick={() => void run(null)}>
          {busy ? "处理中…" : "检查旧版记录"}
        </Button>
      )}
      {notice ? <p role="status">{notice}</p> : null}
    </section>
  );
}
