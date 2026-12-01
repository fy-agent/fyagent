import type { ChangePlan } from "../../../shared/features/change-plans";

export function hasElevatedPlanRisk(plan: ChangePlan): boolean {
  if (plan.secretCapability === "secret_dependency_unavailable") return true;
  return plan.risks.some(
    (risk) => risk.severity !== "notice" && risk.severity !== "info",
  );
}
