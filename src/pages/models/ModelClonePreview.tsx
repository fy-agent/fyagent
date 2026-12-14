import { Badge, Checkbox, InlineNotice } from "../../shared/ui/primitives";
import type { CloneTargetFieldPlan } from "./cloneFieldPlan";

export function ModelClonePreview({
  plans,
  hasLossyChanges,
  lossyConfirmed,
  onLossyConfirmedChange,
  disabled,
}: {
  readonly plans: readonly CloneTargetFieldPlan[];
  readonly hasLossyChanges: boolean;
  readonly lossyConfirmed: boolean;
  readonly onLossyConfirmedChange: (checked: boolean) => void;
  readonly disabled: boolean;
}) {
  return (
    <section className="fy-preset-batch-preview" aria-label="克隆预览">
      <strong>即将改动的配置文件</strong>
      <p className="fy-preset-batch-paths">
        以下按目标软件逐项列出保留、转换、丢弃与覆盖字段及凭据引用方式，写入前自动备份。
      </p>
      <ul className="fy-clone-plan-list">
        {plans.map((plan) => (
          <li key={plan.target} className="fy-clone-plan-card">
            <div className="fy-clone-plan-header">
              <strong>{plan.targetLabel}</strong>
              <code>{plan.modelId}</code>
              <span className="fy-preset-batch-paths">
                <code>{plan.baseUrl}</code>
              </span>
              {plan.isLossy ? (
                <Badge tone="warning">含字段转换或覆盖</Badge>
              ) : (
                <Badge tone="neutral">无损新增</Badge>
              )}
            </div>
            {plan.paths.length > 0 ? (
              <div className="fy-preset-batch-paths">
                文件：{plan.paths.join(" , ")}
              </div>
            ) : null}
            <dl className="fy-clone-field-grid">
              <div>
                <dt>保留字段</dt>
                <dd>{plan.preserved.join("；")}</dd>
              </div>
              {plan.converted.length > 0 ? (
                <div>
                  <dt>转换字段</dt>
                  <dd>{plan.converted.join("；")}</dd>
                </div>
              ) : null}
              {plan.dropped.length > 0 ? (
                <div>
                  <dt>丢弃/不迁移字段</dt>
                  <dd>{plan.dropped.join("；")}</dd>
                </div>
              ) : null}
              <div>
                <dt>覆盖范围</dt>
                <dd>{plan.overwritten.join("；")}</dd>
              </div>
              <div>
                <dt>敏感凭据引用</dt>
                <dd>{plan.credentialStatus}</dd>
              </div>
            </dl>
            {plan.warning ? (
              <InlineNotice tone="warning">{plan.warning}</InlineNotice>
            ) : null}
          </li>
        ))}
      </ul>
      {hasLossyChanges ? (
        <div className="fy-models-checkbox-row fy-models-checkbox-row-inline">
          <Checkbox
            checked={lossyConfirmed}
            disabled={disabled}
            onCheckedChange={onLossyConfirmedChange}
            label="我已知晓上述字段转换、丢弃与覆盖范围，确认按此范围克隆写入"
          />
          <span>
            我已知晓上述字段转换、丢弃与覆盖范围，确认按此范围克隆写入
          </span>
        </div>
      ) : null}
    </section>
  );
}
