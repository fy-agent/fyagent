import type { WorkbenchMethodItem } from "../../../shared/features/workbench-methods";
import { Button } from "../../../shared/ui/Button";
import { Badge } from "../../../shared/ui/primitives";
import { formatRevisionTime } from "./copy";

export interface MethodHistoryListProps {
  item: WorkbenchMethodItem;
  selectedRevisionNumber: number;
  disabled: boolean;
  rollbackDisabled: boolean;
  onSelectRevision: (revision: number) => void;
  onRollback: (targetRevision: number) => void;
}

export function MethodHistoryList({
  item,
  selectedRevisionNumber,
  disabled,
  rollbackDisabled,
  onSelectRevision,
  onRollback,
}: MethodHistoryListProps) {
  const ordered = [...item.revisions].reverse();

  return (
    <section className="fy-methods-card" aria-label="历史版本">
      <div className="fy-methods-section-head">
        <h3>历史版本</h3>
        <span className="fy-methods-muted">
          共 {String(item.revisions.length)} 个版本（修改与回退均追加新版本）
        </span>
      </div>

      <ol className="fy-methods-history-list">
        {ordered.map((rev) => {
          const isCurrent = rev.revision === item.currentRevision;
          const isSelected = rev.revision === selectedRevisionNumber;
          return (
            <li
              key={rev.revision}
              className="fy-methods-history-item"
              data-selected={isSelected ? "true" : undefined}
            >
              <div className="fy-methods-history-main">
                <div className="fy-methods-chips">
                  <strong>{`v${String(rev.revision)}`}</strong>
                  {isCurrent && <Badge tone="accent">当前</Badge>}
                  {rev.restoredFrom !== null && (
                    <Badge tone="neutral">
                      {`回退自 v${String(rev.restoredFrom)}`}
                    </Badge>
                  )}
                  {rev.requiresRebind && (
                    <Badge tone="warning">需重新绑定</Badge>
                  )}
                  {rev.verified && <Badge tone="ok">已稳定复用</Badge>}
                </div>
                <div className="fy-methods-history-meta">
                  <span>{formatRevisionTime(rev.createdAtMs)}</span>
                  <span>{`已完成 ${String(rev.completedRuns)} 次`}</span>
                </div>
              </div>

              <div className="fy-methods-actions">
                <Button
                  disabled={disabled || isSelected}
                  aria-current={isSelected ? "true" : undefined}
                  onClick={() => onSelectRevision(rev.revision)}
                >
                  {isSelected ? "正在查看" : `查看 v${String(rev.revision)}`}
                </Button>
                {!isCurrent && (
                  <Button
                    disabled={disabled || rollbackDisabled}
                    onClick={() => onRollback(rev.revision)}
                  >
                    {`回退 v${String(rev.revision)} 为新版本`}
                  </Button>
                )}
              </div>
            </li>
          );
        })}
      </ol>
    </section>
  );
}
