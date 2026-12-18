import type { ChangePlanErrorCode } from "../change-plans";

export type CredentialChangePlanErrorCode =
  | "credential_read_failed"
  | "managed_binding_unavailable"
  | "invalid_configuration"
  | "missing_api_key"
  | "secret_dependency_unavailable";

export const CREDENTIAL_CHANGE_PLAN_ERROR_CODES =
  new Set<CredentialChangePlanErrorCode>([
    "credential_read_failed",
    "managed_binding_unavailable",
    "invalid_configuration",
    "missing_api_key",
    "secret_dependency_unavailable",
  ]);

export function isCredentialChangePlanErrorCode(
  code: string | null | undefined,
): code is CredentialChangePlanErrorCode {
  return (
    typeof code === "string" &&
    CREDENTIAL_CHANGE_PLAN_ERROR_CODES.has(
      code as CredentialChangePlanErrorCode,
    )
  );
}

export const CHANGE_PLAN_ERROR_CODES = new Set<ChangePlanErrorCode>([
  "unsupported_operation",
  "invalid_target",
  "target_not_found",
  "target_already_current",
  "proxy_route_required",
  "credential_read_failed",
  "managed_binding_unavailable",
  "invalid_configuration",
  "missing_api_key",
  "secret_dependency_unavailable",
  "invalid_digest",
  "expired",
  "consumed",
  "stale",
  "plan_not_found",
  "job_not_found",
  "internal",
]);

export const JOB_REFRESH_INTERVAL_MS = 1000;

// Apply rejections that the native admission check returns before any job or
// write exists. `consumed`, `job_not_found` and `internal` may hide an earlier
// admission, so they never qualify.
const PREFLIGHT_REJECTION_CODES = new Set<ChangePlanErrorCode>([
  "unsupported_operation",
  "invalid_target",
  "target_not_found",
  "target_already_current",
  "proxy_route_required",
  "credential_read_failed",
  "managed_binding_unavailable",
  "invalid_configuration",
  "missing_api_key",
  "secret_dependency_unavailable",
  "invalid_digest",
  "expired",
  "stale",
  "repreview_required",
  "plan_not_found",
]);

export function isPreflightRejectionCode(
  code: ChangePlanErrorCode | null | undefined,
): boolean {
  return code != null && PREFLIGHT_REJECTION_CODES.has(code);
}

export function isActiveJobStatus(status: string): boolean {
  return status === "planned" || status === "running";
}

export function changePlanErrorCode(error: unknown): ChangePlanErrorCode {
  const candidate =
    typeof error === "string"
      ? error.trim()
      : typeof error === "object" && error !== null && "code" in error
        ? typeof error.code === "string"
          ? error.code.trim()
          : null
        : error instanceof Error
          ? error.message.trim()
          : typeof error === "object" &&
              error !== null &&
              "message" in error &&
              typeof error.message === "string"
            ? error.message.trim()
            : null;
  return typeof candidate === "string" &&
    CHANGE_PLAN_ERROR_CODES.has(candidate as ChangePlanErrorCode)
    ? (candidate as ChangePlanErrorCode)
    : "internal";
}
