import { useEffect, useRef, useState } from "react";

import { Button } from "../../ui/Button";
import { Dialog } from "../../ui/Dialog";
import type {
  ChangeSnapshotSummary,
  InterruptedConfigPreview,
} from "../change-snapshots";
import { useFeatures } from "../provider";
import { formatSnapshotAppLabel } from "./formatters";

export type ReviewOutcome = "kept" | "unconfirmed" | "unavailable";

export function InterruptedConfigAction({
  item,
  disabled,
  onResult,
}: {
  item: ChangeSnapshotSummary;
  disabled: boolean;
  onResult: (outcome: ReviewOutcome) => void;
}) {
  const {
    ports: { changeSnapshots },
  } = useFeatures();
  const [review, setReview] = useState<
    InterruptedConfigPreview | "loading" | null
  >(null);
  const [saving, setSaving] = useState(false);
  const origin = useRef<HTMLElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const session = useRef(0);
  const submitting = useRef(false);

  useEffect(
    () => () => {
      session.current++;
    },
    [],
  );

  const check = async () => {
    if (review || disabled) return;
    const current = ++session.current;
    setReview("loading");
    try {
      const result = await changeSnapshots.previewInterruptedConfig(
        item.snapshotId,
      );
      if (current === session.current) setReview(result);
    } catch {
      if (current !== session.current) return;
      setReview(null);
      onResult("unavailable");
    }
  };

  const dismiss = () => {
    if (submitting.current) return;
    session.current++;
    setReview(null);
  };

  const confirm = async () => {
    if (!review || review === "loading" || disabled || submitting.current)
      return;
    submitting.current = true;
    setSaving(true);
    let outcome: ReviewOutcome;
    try {
      await changeSnapshots.keepInterruptedConfig(
        item.snapshotId,
        review.reviewId,
      );
      outcome = "kept";
    } catch {
      outcome = "unconfirmed";
    }
    submitting.current = false;
    setSaving(false);
    setReview(null);
    onResult(outcome);
  };

  return (
    <>
      <Button
        disabled={disabled}
        dialogOriginRef={origin}
        onClick={() => void check()}
      >
        核对中断操作
      </Button>
      <Dialog
        open={review !== null}
        originRef={origin}
        initialFocusRef={cancel}
        dismissible={!saving}
        onOpenChange={(open) => {
          if (!open) dismiss();
        }}
        size="comfortable"
        title="核对中断操作"
        description="上次操作的结果仍不确定。请先核对当前配置，再决定是否保留。"
        actions={
          <>
            <Button ref={cancel} disabled={saving} onClick={dismiss}>
              取消
            </Button>
            {review && review !== "loading" ? (
              <Button
                disabled={disabled || saving}
                onClick={() => void confirm()}
              >
                {saving ? "正在确认…" : "保留当前配置"}
              </Button>
            ) : null}
          </>
        }
      >
        <div className="fy-change-history-conflict-body">
          <p>
            <strong>
              {[...item.apps.map(formatSnapshotAppLabel), item.summary].join(
                " · ",
              )}
            </strong>
          </p>
          {review === "loading" ? (
            <p role="status">正在核对当前配置…</p>
          ) : review ? (
            <>
              <p>
                与操作前相比，配置文件{review.filesChanged ? "有" : "无"}
                变化，本机记录{review.databaseChanged ? "有" : "无"}变化。
              </p>
              <p>
                确认后只解除这条记录的限制，当前配置不变，也不会重新执行原操作。
              </p>
              {item.affectedPaths.length ? (
                <ul className="fy-snapshot-path-list" aria-label="涉及的文件">
                  {item.affectedPaths.map((path) => (
                    <li key={path}>
                      <code>{path}</code>
                    </li>
                  ))}
                </ul>
              ) : null}
            </>
          ) : null}
        </div>
      </Dialog>
    </>
  );
}
