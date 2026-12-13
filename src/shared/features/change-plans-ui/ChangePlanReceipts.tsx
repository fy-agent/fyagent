import { useLayoutEffect, useRef, useState, type Ref } from "react";

import { Button } from "../../ui/Button";
import { Dialog } from "../../ui/Dialog";
import { usePersistentVisibility } from "../../ui/PersistentSurface";
import {
  matchesChangeJob,
  type ChangeJobSnapshot,
  type ChangePlan,
  type ChangePlanOperation,
  type ChangePlanReceiptQuery,
} from "../change-plans";
import { useFeatures } from "../provider";
import { presentPlanReceipt } from "./view-model";
import "./apply-workspace.css";

const titles: Record<ChangePlanOperation, string> = {
  codex_provider_switch: "Codex 切换记录",
  codex_provider_upsert_and_switch: "Codex 保存记录",
  workbuddy_models_save: "WorkBuddy 模型保存记录",
  workbuddy_subscription_save: "WorkBuddy 订阅保存记录",
};
type Row = ReturnType<typeof presentPlanReceipt>;
type Identity = Pick<ChangePlan, "planId" | "targetProviderId"> &
  Partial<Pick<ChangeJobSnapshot, "jobId" | "revision" | "eventSeq">>;
type Destination = {
  operation: ChangePlanOperation;
  cursors: readonly string[];
  selected?: Identity;
};
type View = Destination & {
  result: "loading" | "failed" | { rows: Row[]; next: string | null };
};

function identity({
  planId,
  jobId,
  targetProviderId,
  revision,
  eventSeq,
}: Identity): Identity {
  return { planId, jobId, targetProviderId, revision, eventSeq };
}

function matches(row: Row, expected: Identity) {
  return (
    row.planId === expected.planId &&
    row.targetProviderId === expected.targetProviderId &&
    (!expected.jobId || row.jobId === expected.jobId) &&
    row.revision >= (expected.revision ?? 0) &&
    row.eventSeq >= (expected.eventSeq ?? 0)
  );
}

interface Props {
  operation: ChangePlanOperation;
  active: boolean;
  current?: ChangePlan | ChangeJobSnapshot;
  buttonRef?: Ref<HTMLButtonElement>;
}

export function ChangePlanReceipts({
  active,
  operation,
  current,
  buttonRef,
}: Props) {
  const visible = usePersistentVisibility();
  if (!active || !visible) return null;
  return (
    <ReceiptLookup
      key={JSON.stringify([
        operation,
        current?.planId,
        current?.targetProviderId,
      ])}
      operation={operation}
      current={current}
      buttonRef={buttonRef}
    />
  );
}

// No job observer, settlement callback or write controls belong to a historical read.
function ReceiptLookup({
  operation,
  current,
  buttonRef,
}: Omit<Props, "active">) {
  const { ports } = useFeatures();
  const origin = useRef<HTMLElement | null>(null);
  const summary = useRef<HTMLParagraphElement>(null);
  const serial = useRef(0);
  // Reject stale refreshes without retaining provider labels, jobs or draft data.
  const seen = useRef(new Map<string, Identity>());
  const [view, setView] = useState<View | null>(null);
  const latest = useRef(current);
  useLayoutEffect(() => {
    latest.current = current;
    if (!current || !("jobId" in current)) return;
    // An exact read can outlive both plan admission and a newer job event.
    // Neither a late prop nor a fallback to the plan can lower either bound.
    const prior = seen.current.get(current.planId);
    if (prior?.jobId && prior.jobId !== current.jobId) return;
    seen.current.set(current.planId, {
      ...identity(current),
      revision: Math.max(prior?.revision ?? 0, current.revision),
      eventSeq: Math.max(prior?.eventSeq ?? 0, current.eventSeq),
    });
  }, [current]);
  useLayoutEffect(
    () => () => {
      serial.current++;
    },
    [],
  );
  const close = () => {
    serial.current++;
    setView(null);
  };
  const read = async ({ operation, cursors, selected }: Destination) => {
    const attempt = ++serial.current;
    const destination = {
      operation,
      cursors,
      selected: selected && identity(selected),
    };
    const cursor = cursors[cursors.length - 1];
    const input: ChangePlanReceiptQuery = selected
      ? { operation, planId: selected.planId }
      : cursor
        ? { operation, beforePlanId: cursor }
        : { operation };
    summary.current?.focus();
    setView({ ...destination, result: "loading" });
    try {
      const page = await ports.changePlans.readChangePlanReceipts(input);
      if (attempt !== serial.current) return;
      const expected = latest.current;
      const rows = page.items.map(presentPlanReceipt);
      if (
        (selected && rows.length > 1) ||
        page.items.some(
          (item) =>
            item.operation !== operation ||
            (expected && !matchesChangeJob(item.job, expected)),
        ) ||
        rows.some((row) => {
          const previous = seen.current.get(row.planId);
          return (
            (selected && !matches(row, selected)) ||
            (previous && !matches(row, previous))
          );
        }) ||
        (page.nextBeforePlanId && cursors.includes(page.nextBeforePlanId))
      ) {
        throw new Error("Change receipt mismatch");
      }
      for (const row of rows) seen.current.set(row.planId, identity(row));
      setView({
        ...destination,
        result: { rows, next: page.nextBeforePlanId },
      });
    } catch {
      if (attempt === serial.current)
        setView({ ...destination, result: "failed" });
    }
  };

  // Invalidate the old result in place, preserving the dialog and the user's
  // current focus. A new read must still be requested explicitly.
  if (
    current &&
    view &&
    typeof view.result === "object" &&
    view.result.rows.some((row) => !matches(row, current))
  ) {
    setView({ ...view, result: "failed" });
  }
  const result = view?.result;
  const rows = typeof result === "object" ? result.rows : [];
  const next = typeof result === "object" ? result.next : null;
  const otherMode =
    view?.operation === "workbuddy_models_save"
      ? "workbuddy_subscription_save"
      : view?.operation === "workbuddy_subscription_save"
        ? "workbuddy_models_save"
        : null;
  return (
    <>
      <Button
        ref={buttonRef}
        dialogOriginRef={origin}
        aria-haspopup="dialog"
        onClick={() => void read({ operation, cursors: [], selected: current })}
      >
        {current
          ? "查看本次结果"
          : operation === "codex_provider_switch"
            ? "查看切换记录"
            : "查看保存记录"}
      </Button>
      <Dialog
        open={view !== null}
        onOpenChange={(open) => {
          if (!open) close();
        }}
        originRef={origin}
        initialFocusRef={summary}
        title={titles[view?.operation ?? operation]}
      >
        {view ? (
          <>
            <p
              tabIndex={-1}
              ref={summary}
              role="status"
              className="fy-apply-usage"
            >
              {result === "loading"
                ? "正在读取记录…"
                : result === "failed"
                  ? "无法核对记录，请稍后刷新。请勿重复提交。"
                  : !rows.length
                    ? view.selected
                      ? "暂未找到这次记录，结果仍不确定。请稍后刷新，勿重复提交。"
                      : "暂无受理记录。若刚提交，请稍后刷新。"
                    : view.selected
                      ? "这是该次操作的记录。请在目标软件中检查当前设置。"
                      : `第 ${view.cursors.length + 1} 页，按受理时间列出。查看详情不会重复提交。`}
            </p>
            <div className="fy-source-switch-notice-actions">
              {view.selected && !current ? (
                <Button
                  onClick={() => void read({ ...view, selected: undefined })}
                >
                  返回列表
                </Button>
              ) : null}
              {!view.selected && otherMode ? (
                <Button
                  onClick={() =>
                    void read({ operation: otherMode, cursors: [] })
                  }
                >
                  {otherMode === "workbuddy_models_save"
                    ? "查看模型记录"
                    : "查看订阅记录"}
                </Button>
              ) : null}
              <Button
                disabled={result === "loading"}
                onClick={() => void read(view)}
              >
                刷新记录
              </Button>
            </div>
            {rows.length ? (
              <ol className="fy-apply-resource-list">
                {rows.map((row, index) => (
                  <li key={row.planId}>
                    <div className="fy-plan-receipt">
                      <strong>{row.name}</strong>
                      <span>{row.time}</span>
                      <span>{row.status}</span>
                    </div>
                    {!view.selected ? (
                      <Button
                        aria-label={`查看详情，第 ${index + 1} 条，${row.name}`}
                        onClick={() => void read({ ...view, selected: row })}
                      >
                        查看详情
                      </Button>
                    ) : null}
                  </li>
                ))}
              </ol>
            ) : null}
            {view.selected &&
              rows.map((row) => (
                <section key={row.planId} aria-label="各项核对结果">
                  <ul className="fy-apply-resource-list">
                    {row.resources.map((item) => (
                      <li key={item.key} data-tone={item.tone}>
                        <span>{item.label}</span>
                        <strong>{item.statusLabel}</strong>
                      </li>
                    ))}
                  </ul>
                  {row.partial?.unverifiedCount ? (
                    <p>
                      有 {row.partial.unverifiedCount}{" "}
                      项待核对，请检查当前配置。
                    </p>
                  ) : null}
                  {row.partial?.remainingEffects.length ? (
                    <p>请重点核对{row.partial.remainingEffects.join("、")}。</p>
                  ) : null}
                  {row.partial?.manualActions.length ? (
                    <p>建议{row.partial.manualActions.join("、")}。</p>
                  ) : null}
                  {row.restart ? <p>请重新打开目标软件后检查。</p> : null}
                </section>
              ))}
            {!view.selected && (view.cursors.length > 0 || next) ? (
              <div className="fy-source-switch-notice-actions">
                {view.cursors.length ? (
                  <Button
                    onClick={() =>
                      void read({ ...view, cursors: view.cursors.slice(0, -1) })
                    }
                  >
                    上一页
                  </Button>
                ) : null}
                {next ? (
                  <Button
                    onClick={() =>
                      void read({ ...view, cursors: [...view.cursors, next] })
                    }
                  >
                    下一页
                  </Button>
                ) : null}
              </div>
            ) : null}
          </>
        ) : null}
      </Dialog>
    </>
  );
}
