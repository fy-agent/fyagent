import type { ChangePlanThreeLineSummaryModel } from "./view-model";

export type ChangePlanThreeLineSummaryProps = {
  readonly headingId: string;
  readonly focusableHeading?: boolean;
  readonly summary: ChangePlanThreeLineSummaryModel;
};

export function ChangePlanThreeLineSummary({
  headingId,
  focusableHeading,
  summary,
}: ChangePlanThreeLineSummaryProps) {
  return (
    <section
      className="fy-apply-pane fy-apply-summary"
      data-testid="change-plan-three-line-summary"
      aria-labelledby={headingId}
    >
      <div className="fy-apply-summary-header">
        <h3 id={headingId} tabIndex={focusableHeading ? -1 : undefined}>
          本次变更摘要
        </h3>
        <p className="fy-apply-summary-note">{summary.adoptionNote}</p>
      </div>
      <dl className="fy-apply-summary-list">
        {summary.rows.map((row) => (
          <div
            key={row.key}
            className="fy-apply-summary-row"
            data-summary-row={row.key}
            data-verification={row.verificationStatus}
          >
            <dt>{row.label}</dt>
            <dd>
              <span>{row.value}</span>
              {row.verificationStatus === "unverified" ? (
                <span className="fy-apply-summary-badge">需在官方核对</span>
              ) : null}
            </dd>
          </div>
        ))}
      </dl>
    </section>
  );
}
