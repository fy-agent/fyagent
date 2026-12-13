import type {
  ChangeJobSnapshot,
  ChangePlan,
  ChangePlanReceipt,
} from "../change-plans";
import type { CredentialChangePlanErrorCode } from "./changePlanErrors";

export type CredentialErrorActionKind =
  | "retry_credential"
  | "open_auth"
  | "focus_configuration"
  | "focus_api_key"
  | "recheck_credential";

export type CredentialErrorPresentation = {
  readonly code: CredentialChangePlanErrorCode;
  readonly title: string;
  readonly description: string;
  readonly statusLabel: string;
  readonly action: {
    readonly kind: CredentialErrorActionKind;
    readonly label: string;
  };
  readonly retryLabel: string;
};

export function describeChangePlanCredentialError(
  code: string | null | undefined,
): CredentialErrorPresentation | null {
  switch (code) {
    case "credential_read_failed":
      return {
        code,
        title: "无法读取系统凭据",
        description:
          "无法读取系统凭据，配置尚未保存。请检查系统凭据库状态后重试。",
        statusLabel: "凭据读取失败",
        action: { kind: "retry_credential", label: "检查凭据" },
        retryLabel: "重新验证",
      };
    case "managed_binding_unavailable":
      return {
        code,
        title: "受管账号连接不可用",
        description: "当前受管账号连接不可用，请前往账号与认证检查。",
        statusLabel: "需检查账号认证",
        action: { kind: "open_auth", label: "前往账号与认证" },
        retryLabel: "重新检查",
      };
    case "invalid_configuration":
      return {
        code,
        title: "连接配置格式异常",
        description: "当前连接配置格式异常，请核对地址或配置项后重试。",
        statusLabel: "配置格式异常",
        action: { kind: "focus_configuration", label: "检查地址与配置" },
        retryLabel: "重试",
      };
    case "missing_api_key":
      return {
        code,
        title: "尚未填写 API Key",
        description: "尚未填写 API Key，请补充后再保存。",
        statusLabel: "需要 API Key",
        action: { kind: "focus_api_key", label: "填写 API Key" },
        retryLabel: "重试",
      };
    case "secret_dependency_unavailable":
      return {
        code,
        title: "暂时无法验证凭据",
        description: "暂时无法验证凭据，请重新检查。",
        statusLabel: "需重新检查",
        action: { kind: "recheck_credential", label: "重新检查" },
        retryLabel: "重新检查",
      };
    default:
      return null;
  }
}

export type ApplyTone =
  | "neutral"
  | "success"
  | "warning"
  | "danger"
  | "unknown";

export type ApplyViewMode =
  | "preview"
  | "running"
  | "succeeded"
  | "warning"
  | "failed"
  | "recovery"
  | "regenerate"
  | "blocked"
  | "unknown";

export type ApplyWorkspaceError = {
  readonly code: string;
  readonly message?: string;
};

export type ApplyStepPresentation = {
  readonly key: string;
  readonly label: string;
  readonly detail: string;
  readonly status: "pending" | "running" | "succeeded" | "failed" | "skipped";
  readonly current: boolean;
};

export type ApplyResourcePresentation = {
  readonly key: string;
  readonly label: string;
  readonly statusLabel: string;
  readonly tone: ApplyTone;
};

export type ApplyRiskPresentation = {
  readonly key: string;
  readonly label: string;
  readonly levelLabel: string;
};

export type ChangePlanSummaryRowKey =
  | "affected_software"
  | "permission_scope"
  | "billing_source";

export type ChangePlanSummaryRow = {
  readonly key: ChangePlanSummaryRowKey;
  readonly label: string;
  readonly value: string;
  readonly verificationStatus?: "unverified";
};

export type ChangePlanThreeLineSummaryModel = {
  readonly rows: readonly [
    ChangePlanSummaryRow,
    ChangePlanSummaryRow,
    ChangePlanSummaryRow,
  ];
  readonly adoptionNote: string;
};

export type ApplyPreviewModel = {
  readonly semantic: {
    readonly summary: string;
  };
  readonly risk: {
    readonly restartLabel: string | null;
    readonly items: readonly ApplyRiskPresentation[];
    readonly empty: boolean;
  };
  readonly scope: {
    readonly readLabels: readonly string[];
    readonly writeLabels: readonly string[];
    readonly secretLabel: string;
    readonly expiresLabel: string;
  };
  readonly recovery: {
    readonly rollbackLabel: string;
    readonly interruptionLabel: string;
  };
};

export type ApplyPartialTruth = {
  readonly succeededCount: number;
  readonly compensatedCount: number;
  readonly unverifiedCount: number;
  readonly unconfirmed: boolean;
  readonly remainingEffects: readonly string[];
  readonly manualActions: readonly string[];
};

export type ApplyPresentation = {
  readonly mode: ApplyViewMode;
  readonly tone: ApplyTone;
  readonly title: string;
  readonly description: string;
  readonly statusLabel: string;
  readonly usageEvidenceCopy: string | null;
  readonly plan: ChangePlan | null;
  readonly preview: ApplyPreviewModel | null;
  readonly partialTruth: ApplyPartialTruth | null;
  readonly steps: readonly ApplyStepPresentation[];
  readonly resources: readonly ApplyResourcePresentation[];
  readonly canConfirm: boolean;
  readonly canRegenerate: boolean;
  readonly regenerateLabel: string;
  readonly credentialAction: CredentialErrorPresentation["action"] | null;
  readonly confirmLabel: string;
};

export type SaveReconciliation =
  | { readonly status: "pending" | "unconfirmed" }
  | {
      readonly status: "confirmed";
      readonly jobId: string;
      readonly revision: number;
    };

type ViewOptions = {
  readonly admissionUnknown?: boolean;
  readonly reconciliation?: SaveReconciliation;
  readonly busy: boolean;
  readonly error: ApplyWorkspaceError | null;
  readonly nowMs?: number;
};

const REGENERATE_ERRORS = new Set([
  "expired",
  "stale",
  "consumed",
  "invalid_digest",
  "plan_not_found",
]);

const STEP_LABELS = {
  precheck: "检查当前配置",
  snapshot: "准备恢复信息",
  managed_write: "写入配置",
  readback: "确认保存结果",
  finalize: "完成",
} as const satisfies Record<ChangeJobSnapshot["steps"][number]["kind"], string>;

const STEP_STATUS_LABELS = {
  pending: "等待中",
  running: "进行中",
  succeeded: "已完成",
  failed: "失败",
  compensating: "正在恢复原设置",
  compensated: "已恢复原设置",
  skipped: "已跳过",
} as const satisfies Record<
  ChangeJobSnapshot["steps"][number]["status"],
  string
>;

const RESOURCE_LABELS = {
  provider_db_current: "FyAgent 当前 Provider",
  device_current: "Codex 当前 Provider",
  target_definition: "目标 Provider 设置",
  codex_live_projection: "Codex 配置文件",
  work_buddy_models_config: "WorkBuddy 模型设置",
  work_buddy_backup: "WorkBuddy 配置备份",
  work_buddy_subscription_binding: "WorkBuddy 订阅来源",
} as const satisfies Record<
  ChangeJobSnapshot["resources"][number]["kind"],
  string
>;

const MANUAL_ACTION_LABELS = {
  retry_readback: "重新检查当前配置",
  review_configuration: "检查配置",
} as const satisfies Record<
  NonNullable<ChangeJobSnapshot["partialResult"]>["manualActions"][number],
  string
>;

function assertNever(value: never): never {
  throw new Error(`Unhandled Apply state: ${String(value)}`);
}

function restartExpectationLabel(
  value: ChangePlan["restartExpectation"],
): string | null {
  switch (value) {
    case "recommended":
      return "建议重启 Codex";
    case "not_required":
      return null;
    case "unknown":
      return "待核对";
    default:
      return assertNever(value);
  }
}

function secretCapabilityLabel(value: ChangePlan["secretCapability"]): string {
  switch (value) {
    case "no_new_credential_material":
      return "不会新增或更改登录凭据";
    case "secret_dependency_unavailable":
      return "暂时无法验证凭据，请重新检查";
    default:
      return assertNever(value);
  }
}

function riskLabel(code: string): string {
  switch (code) {
    case "local_configuration_write":
      return "将修改本机配置文件";
    case "save_provider_then_set_current":
      return "保存后会设为当前 Provider";
    case "existing_model_ids_will_be_updated":
      return "同名模型会更新现有设置";
    case "CODEX_WEBSOCKET_NON_GPT_MODEL":
      return "当前模型可能与此连接方式不兼容，请确认后使用";
    case "CODEX_WEBSOCKET_PROXY_MAY_BE_UNSUPPORTED":
      return "当前网络代理可能影响连接，请确认后使用";
    default:
      return "存在需要留意的配置变化";
  }
}

const DISPLAY_LABEL_LIMIT = 80;
const TOKEN_LIKE_PATTERN =
  /(?:^|[\s:=/"'([])(?:sk|pk|rk|ak|ghp|gho|github_pat|xox[baprs]|AIza)[-_A-Za-z0-9]{6,}|\bBearer\s+\S+|\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}|(?:api[_-]?key|access[_-]?token|auth[_-]?token|token|secret|password)\s*[:=]\s*\S+|\b[0-9a-f]{32,}\b/iu;

function hasControlChar(value: string): boolean {
  for (let index = 0; index < value.length; index += 1) {
    const code = value.charCodeAt(index);
    if (code <= 0x1f || code === 0x7f) {
      return true;
    }
  }
  return false;
}

function hasPathSignature(value: string): boolean {
  return (
    value.startsWith("/") ||
    value.startsWith("~/") ||
    value.startsWith("\\") ||
    value.startsWith("./") ||
    value.startsWith("../") ||
    /^[A-Za-z]:/u.test(value) ||
    /^file:/iu.test(value) ||
    value.includes("/") ||
    value.includes("\\")
  );
}

export function sanitizeDisplayLabel(value: string): string | null {
  const trimmed = value.trim();
  if (
    !trimmed ||
    hasControlChar(trimmed) ||
    hasPathSignature(trimmed) ||
    TOKEN_LIKE_PATTERN.test(trimmed)
  ) {
    return null;
  }
  return Array.from(trimmed).slice(0, DISPLAY_LABEL_LIMIT).join("");
}

function sanitizeEndpointDisplay(value: string): string | null {
  const trimmed = value.trim();
  if (!trimmed || hasControlChar(trimmed) || /^file:/iu.test(trimmed)) {
    return null;
  }
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return null;
    }
    if (!parsed.hostname || TOKEN_LIKE_PATTERN.test(parsed.hostname)) {
      return null;
    }
    const cleanPath = parsed.pathname === "/" ? "" : parsed.pathname;
    if (cleanPath && TOKEN_LIKE_PATTERN.test(cleanPath)) {
      return null;
    }
    return `${parsed.origin}${cleanPath}`;
  } catch {
    return null;
  }
}

function sanitizePublicServiceHost(value: string): string | null {
  const trimmed = value.trim();
  if (!trimmed || hasControlChar(trimmed) || /^file:/iu.test(trimmed)) {
    return null;
  }
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return null;
    }
    const hostname = parsed.hostname.toLowerCase();
    if (
      !hostname ||
      hostname === "localhost" ||
      hostname === "127.0.0.1" ||
      hostname === "::1" ||
      hostname === "[::1]" ||
      hostname === "0.0.0.0" ||
      TOKEN_LIKE_PATTERN.test(parsed.host)
    ) {
      return null;
    }
    return parsed.host;
  } catch {
    return null;
  }
}

/** Historical evidence is local to this operation and cannot prove current client adoption. */
export function presentPlanReceipt({
  operation,
  targetProviderName,
  job,
}: ChangePlanReceipt) {
  const name =
    operation === "workbuddy_subscription_save"
      ? "WorkBuddy 账号订阅"
      : operation === "workbuddy_models_save"
        ? (sanitizePublicServiceHost(targetProviderName) ??
          "WorkBuddy 模型设置")
        : (sanitizeDisplayLabel(targetProviderName) ?? "Codex 配置");
  const partial = projectPartialTruth(job);
  const status = () => {
    if (job.recoveryState === "recovery_required") return "结果待核对";
    if (job.status === "planned" || job.status === "running") return "处理中";
    if (
      job.status === "cancelled" &&
      job.resultCode === "cancelled_before_write"
    )
      return "保存前已取消";
    if (confirmedRestoration(job)) return "保存失败，已恢复原配置";
    if (
      interruptedBeforeWrite(job) &&
      !hasUnconfirmedAuthority(job) &&
      !partial?.unconfirmed &&
      !partial?.remainingEffects.length
    )
      return "本次未写入配置";
    if (
      partial?.unconfirmed ||
      partial?.remainingEffects.length ||
      !job.resources.length ||
      job.resources.some((item) => item.status !== "matched")
    )
      return "结果待核对";
    if (
      job.status === "succeeded" &&
      (job.resultCode === "applied" ||
        job.resultCode === "applied_restart_recommended")
    )
      return "已保存到本机";
    if (job.status === "warning" && job.resultCode === "applied_with_warning")
      return "已保存，请检查当前设置";
    if (
      job.status === "warning" &&
      (job.resultCode === "recovered_target_reached" ||
        job.resultCode === "writer_error_target_reached")
    )
      return "已核对本地配置";
    return "结果待核对";
  };
  return {
    planId: job.planId,
    jobId: job.jobId,
    targetProviderId: job.targetProviderId,
    revision: job.revision,
    eventSeq: job.eventSeq,
    time: new Date(job.createdAt * 1000).toLocaleString("zh-CN", {
      hour12: false,
    }),
    name,
    status: status(),
    resources: job.resources.map(resourcePresentation),
    partial,
    restart: job.restartRequirement === "recommended",
  };
}

function restartGuidanceSuffix(
  software: "Codex" | "WorkBuddy",
  restartExpectation: ChangePlan["restartExpectation"],
): string {
  switch (restartExpectation) {
    case "recommended":
      return `建议重启 ${software} 后核对生效`;
    case "not_required":
      return `写入后请在 ${software} 中核对生效`;
    case "unknown":
      return `写入后请在 ${software} 中核对是否需要重启及生效情况`;
    default:
      return assertNever(restartExpectation);
  }
}

export function isAuthoritativeNoChangeError(
  error: ApplyWorkspaceError | null | undefined,
): boolean {
  return error?.code === "target_already_current";
}

export function buildChangePlanThreeLineSummary(
  plan: ChangePlan,
): ChangePlanThreeLineSummaryModel {
  const secretUnavailable =
    plan.secretCapability === "secret_dependency_unavailable";
  const adoptionNote =
    "写入配置仅更新本机文件，不等于目标软件已采用；完成后请在实际使用时核对。";

  switch (plan.operation) {
    case "codex_provider_switch": {
      const safeLabel = sanitizeDisplayLabel(plan.targetProviderName);
      const billingTarget = safeLabel
        ? `已保存配置「${safeLabel}」`
        : "所选已保存配置";
      return {
        adoptionNote,
        rows: [
          {
            key: "affected_software",
            label: "影响哪些软件",
            value: `Codex（切换已保存配置；仅修改本机配置文件，${restartGuidanceSuffix("Codex", plan.restartExpectation)}）`,
          },
          {
            key: "permission_scope",
            label: "将开放哪些权限",
            value: secretUnavailable
              ? "仅计划更改 Codex 模型来源配置，不额外开放工具、MCP 或系统权限；当前暂时无法验证所需凭据。"
              : "仅更改 Codex 模型来源配置，不额外开放工具、MCP 或系统权限；不会新增或更改登录凭据。",
          },
          {
            key: "billing_source",
            label: "将走哪份计费来源",
            value: `当前计划指向${billingTarget}；无法核实实际付款身份与计费归属，请前往对应服务官方后台核对。`,
            verificationStatus: "unverified",
          },
        ],
      };
    }
    case "codex_provider_upsert_and_switch": {
      const safeLabel = sanitizeDisplayLabel(plan.targetProviderName);
      const billingTarget = safeLabel
        ? `本次保存的配置「${safeLabel}」`
        : "本次保存的 Codex 配置";
      return {
        adoptionNote,
        rows: [
          {
            key: "affected_software",
            label: "影响哪些软件",
            value: `Codex（保存并切换为当前配置；仅修改本机配置文件，${restartGuidanceSuffix("Codex", plan.restartExpectation)}）`,
          },
          {
            key: "permission_scope",
            label: "将开放哪些权限",
            value: secretUnavailable
              ? "仅计划写入 Codex 模型来源配置，不额外开放工具、MCP 或系统权限；当前暂时无法验证所需凭据。"
              : "仅写入 Codex 模型来源配置，不额外开放工具、MCP 或系统权限；不会更改官方账号登录凭据。",
          },
          {
            key: "billing_source",
            label: "将走哪份计费来源",
            value: `当前计划指向${billingTarget}；无法核实实际付款身份与计费归属，请前往对应服务官方后台核对。`,
            verificationStatus: "unverified",
          },
        ],
      };
    }
    case "workbuddy_models_save": {
      const safeHost = sanitizePublicServiceHost(plan.targetProviderName);
      const billingTarget = safeHost
        ? `服务 ${safeHost} 的模型配置`
        : "所配置的 WorkBuddy 模型服务";
      return {
        adoptionNote,
        rows: [
          {
            key: "affected_software",
            label: "影响哪些软件",
            value: `WorkBuddy（更新模型配置；仅修改本机配置文件，${restartGuidanceSuffix("WorkBuddy", plan.restartExpectation)}）`,
          },
          {
            key: "permission_scope",
            label: "将开放哪些权限",
            value: secretUnavailable
              ? "仅计划更新 WorkBuddy 本地模型配置与备份，不额外开放工具、MCP 或系统权限；当前暂时无法验证所需凭据。"
              : "仅更新 WorkBuddy 本地模型配置与备份，不额外开放工具、MCP 或系统权限。",
          },
          {
            key: "billing_source",
            label: "将走哪份计费来源",
            value: `当前计划指向${billingTarget}；无法核实实际付款身份与计费归属，请前往对应服务官方后台核对。`,
            verificationStatus: "unverified",
          },
        ],
      };
    }
    case "workbuddy_subscription_save":
      return {
        adoptionNote,
        rows: [
          {
            key: "affected_software",
            label: "影响哪些软件",
            value: `WorkBuddy（更新模型配置与订阅关联；仅修改本机配置文件，${restartGuidanceSuffix("WorkBuddy", plan.restartExpectation)}）`,
          },
          {
            key: "permission_scope",
            label: "将开放哪些权限",
            value: secretUnavailable
              ? "仅计划更新 WorkBuddy 模型配置、备份与订阅关联，不额外开放工具、MCP 或系统权限；当前暂时无法验证所需凭据。"
              : "仅更新 WorkBuddy 模型配置、备份与订阅关联，不额外开放工具、MCP 或系统权限；使用时需保持 FyAgent 运行。",
          },
          {
            key: "billing_source",
            label: "将走哪份计费来源",
            value:
              "当前计划指向本机已关联的订阅来源；无法核实实际付款身份与计费归属，请前往对应服务官方后台核对。",
            verificationStatus: "unverified",
          },
        ],
      };
    default:
      return assertNever(plan.operation);
  }
}

function riskLevelLabel(severity: string): string {
  switch (severity) {
    case "warning":
      return "注意";
    case "danger":
    case "error":
      return "高风险";
    default:
      return "提示";
  }
}

function previewValidityLabel(plan: ChangePlan): string {
  const seconds = Math.max(0, plan.expiresAt - plan.createdAt);
  const minutes = Math.max(1, Math.ceil(seconds / 60));
  return `${String(minutes)} 分钟内有效`;
}

function createPreviewModel(plan: ChangePlan): ApplyPreviewModel {
  let summary: string;
  if (
    plan.operation === "workbuddy_models_save" ||
    plan.operation === "workbuddy_subscription_save"
  ) {
    const safeEndpoint = sanitizeEndpointDisplay(plan.targetProviderName);
    summary = safeEndpoint
      ? `保存 WorkBuddy 模型设置，服务地址为 ${safeEndpoint}。`
      : "保存 WorkBuddy 模型设置。";
  } else if (plan.operation === "codex_provider_upsert_and_switch") {
    const safeName =
      sanitizeDisplayLabel(plan.targetProviderName) ?? "所选配置";
    summary = `保存 ${safeName} 并设为 Codex 当前 Provider。`;
  } else {
    const safeName =
      sanitizeDisplayLabel(plan.targetProviderName) ?? "所选配置";
    summary = `将 Codex 当前 Provider 切换为 ${safeName}。`;
  }
  return {
    semantic: { summary },
    risk: {
      restartLabel: restartExpectationLabel(plan.restartExpectation),
      items: plan.risks
        .filter(
          (risk) =>
            ![
              "local_configuration_write",
              "save_provider_then_set_current",
            ].includes(risk.code) || risk.severity !== "notice",
        )
        .map((risk, index) => ({
          key: `risk-${String(index)}`,
          label: riskLabel(risk.code),
          levelLabel: riskLevelLabel(risk.severity),
        })),
      empty: plan.risks.every(
        (risk) =>
          [
            "local_configuration_write",
            "save_provider_then_set_current",
          ].includes(risk.code) && risk.severity === "notice",
      ),
    },
    scope: {
      readLabels: plan.adapter.readSet.map((kind) => RESOURCE_LABELS[kind]),
      writeLabels: [...new Set(plan.adapter.writeSet)].map(
        (kind) => RESOURCE_LABELS[kind],
      ),
      secretLabel: secretCapabilityLabel(plan.secretCapability),
      expiresLabel: previewValidityLabel(plan),
    },
    recovery: {
      rollbackLabel:
        "保存失败时会尝试恢复原设置；如果文件已被其他软件修改，会保留新内容并提示你检查。",
      interruptionLabel:
        "如果操作中断，FyAgent 只检查当前设置，不会自动再次修改。",
    },
  };
}

function interruptedBeforeWrite(job: ChangeJobSnapshot): boolean {
  return (
    job.status === "failed" && job.resultCode === "interrupted_before_write"
  );
}

function confirmedRestoration(job: ChangeJobSnapshot): boolean {
  return (
    job.status === "failed" &&
    job.resultCode === "writer_failed_baseline_restored" &&
    job.recoveryState === "succeeded"
  );
}

function projectPartialTruth(
  job: ChangeJobSnapshot | null,
): ApplyPartialTruth | null {
  const partial = job?.partialResult;
  if (!job || !partial || job.status === "planned" || job.status === "running")
    return null;
  const manualActions = partial.manualActions.map(
    (action) => MANUAL_ACTION_LABELS[action],
  );
  if (interruptedBeforeWrite(job) && !manualActions.length)
    manualActions.push(MANUAL_ACTION_LABELS.review_configuration);
  return {
    succeededCount: partial.succeededSteps.length,
    compensatedCount: partial.compensatedSteps.length,
    unverifiedCount: partial.unverifiedSteps.length,
    unconfirmed:
      partial.unverifiedSteps.length > 0 || hasUnconfirmedAuthority(job),
    remainingEffects: partial.remainingEffects.map(
      (kind) => RESOURCE_LABELS[kind],
    ),
    manualActions,
  };
}

function stepStatus(
  status: ChangeJobSnapshot["steps"][number]["status"],
): ApplyStepPresentation["status"] {
  switch (status) {
    case "pending":
      return "pending";
    case "running":
    case "compensating":
      return "running";
    case "succeeded":
    case "compensated":
      return "succeeded";
    case "failed":
    case "skipped":
      return status;
    default:
      return assertNever(status);
  }
}

function resourcePresentation(
  resource: ChangeJobSnapshot["resources"][number],
  index: number,
): ApplyResourcePresentation {
  switch (resource.status) {
    case "matched":
      return {
        key: `${resource.kind}-${String(index)}`,
        label: RESOURCE_LABELS[resource.kind],
        statusLabel: "已确认",
        tone: "success",
      };
    case "pending":
      return {
        key: `${resource.kind}-${String(index)}`,
        label: RESOURCE_LABELS[resource.kind],
        statusLabel: "等待确认",
        tone: "neutral",
      };
    case "mismatched":
      return {
        key: `${resource.kind}-${String(index)}`,
        label: RESOURCE_LABELS[resource.kind],
        statusLabel: "与预期不一致",
        tone: "danger",
      };
    case "unavailable":
      return {
        key: `${resource.kind}-${String(index)}`,
        label: RESOURCE_LABELS[resource.kind],
        statusLabel: "无法确认",
        tone: "unknown",
      };
    default:
      return assertNever(resource.status);
  }
}

export function hasUnconfirmedAuthority(job: ChangeJobSnapshot): boolean {
  if (
    job.recoveryState === "succeeded" &&
    (job.resultCode === "writer_failed_baseline_restored" ||
      job.resultCode === "interrupted_before_write")
  ) {
    return false;
  }
  if (job.recoveryState === "recovery_required") {
    return true;
  }
  return job.resources.some(
    (resource) =>
      resource.status === "mismatched" || resource.status === "unavailable",
  );
}

function terminalPresentation(
  job: ChangeJobSnapshot,
): Pick<
  ApplyPresentation,
  "mode" | "tone" | "title" | "description" | "statusLabel"
> {
  if (hasUnconfirmedAuthority(job)) {
    return {
      mode: "recovery",
      tone: "unknown",
      title: "无法确认配置结果",
      description: job.resources.some(
        (resource) => resource.status === "mismatched",
      )
        ? "当前设置与预期不一致。为避免覆盖已有配置，FyAgent 已停止继续修改。请重新打开页面并检查当前设置。"
        : "为避免覆盖已有配置，FyAgent 已停止继续修改。请重新打开页面并检查当前设置。",
      statusLabel: "需要检查",
    };
  }

  switch (job.status) {
    case "planned":
      return {
        mode: "running",
        tone: "neutral",
        title: "准备应用配置",
        description: "即将开始修改本机设置。",
        statusLabel: "等待开始",
      };
    case "running":
      return {
        mode: "running",
        tone: "neutral",
        title: "正在应用配置",
        description: "请勿关闭 FyAgent，完成后会显示结果。",
        statusLabel: "进行中",
      };
    case "succeeded":
      switch (job.resultCode) {
        case "applied":
          return {
            mode: "succeeded",
            tone: "success",
            title: "配置已应用",
            description: "设置已保存，并已确认当前配置。",
            statusLabel: "已完成",
          };
        case "applied_restart_recommended":
        case "applied_with_warning":
          return {
            mode: "warning",
            tone: "warning",
            title: "配置已应用，请完成后续操作",
            description: "请按提示重启或重新打开目标应用。",
            statusLabel: "需要操作",
          };
        case "recovered_target_reached":
        case "cancelled_before_write":
        case "interrupted_before_write":
        case "planned":
        case "running":
        case "writer_failed_baseline_restored":
        case "writer_error_target_reached":
        case "post_write_mismatch":
        case "readback_unavailable":
        case "recovery_required":
          return {
            mode: "unknown",
            tone: "unknown",
            title: "配置结果无法确认",
            description: "请重新打开页面并检查当前配置。",
            statusLabel: "状态未知",
          };
        default:
          return assertNever(job.resultCode);
      }
    case "warning":
      if (job.resultCode === "recovered_target_reached") {
        return {
          mode: "warning",
          tone: "warning",
          title: "已核对本地配置",
          description: "操作中断后已确认目标设置。请重新打开目标应用检查。",
          statusLabel: "已确认",
        };
      }
      return {
        mode: "warning",
        tone: "warning",
        title: "配置已应用，请完成后续操作",
        description: "请按页面提示检查当前设置。",
        statusLabel: "需要操作",
      };
    case "failed":
      if (interruptedBeforeWrite(job)) {
        return {
          mode: "failed",
          tone: "danger",
          title: "本次未写入配置",
          description:
            "操作在保存前中断。如需继续，请核对当前配置，重新预览并确认。",
          statusLabel: "未保存",
        };
      }
      if (confirmedRestoration(job)) {
        return {
          mode: "failed",
          tone: "danger",
          title: "配置未应用",
          description: "保存失败，已恢复修改前的设置。",
          statusLabel: "失败",
        };
      }
      return {
        mode:
          job.resultCode === "recovery_required" ||
          job.resultCode === "writer_error_target_reached" ||
          job.resultCode === "recovered_target_reached" ||
          job.resultCode === "post_write_mismatch" ||
          job.resultCode === "readback_unavailable"
            ? "recovery"
            : "failed",
        tone: "unknown",
        title: "无法确认配置结果",
        description:
          "为避免覆盖现有设置，FyAgent 已停止继续修改。请重新打开页面并检查。",
        statusLabel: "需要检查",
      };
    case "cancelled":
      return {
        mode: "failed",
        tone: "neutral",
        title: "已取消",
        description: "本次未写入配置。",
        statusLabel: "未保存",
      };
    default:
      return assertNever(job.status);
  }
}

function fallbackErrorPresentation(
  code: string,
): Pick<
  ApplyPresentation,
  "mode" | "tone" | "title" | "description" | "statusLabel"
> {
  switch (code) {
    case "target_not_found":
      return {
        mode: "unknown",
        tone: "unknown",
        title: "未找到目标配置",
        description: "目标配置可能已被移除或更改，请返回重新选择后再试。",
        statusLabel: "配置不存在",
      };
    case "invalid_target":
      return {
        mode: "unknown",
        tone: "unknown",
        title: "当前目标无法预览",
        description: "请检查所选目标配置后重试。",
        statusLabel: "无法预览",
      };
    case "unsupported_operation":
      return {
        mode: "unknown",
        tone: "unknown",
        title: "暂不支持此项更改",
        description: "请前往对应配置页完成修改。",
        statusLabel: "暂不支持",
      };
    case "job_not_found":
      return {
        mode: "unknown",
        tone: "unknown",
        title: "未找到执行记录",
        description: "请关闭后刷新页面检查当前配置。",
        statusLabel: "记录不可用",
      };
    default:
      return {
        mode: "unknown",
        tone: "unknown",
        title: "暂时无法继续",
        description: "请刷新页面后重试。",
        statusLabel: "暂时不可用",
      };
  }
}

function codexPreviewDrift(plan: ChangePlan | null, code?: string) {
  if (
    !plan ||
    plan.requestHeaderPreview ||
    (plan.operation !== "codex_provider_switch" &&
      plan.operation !== "codex_provider_upsert_and_switch")
  )
    return null;
  if (code === "repreview_required")
    return {
      title: "配置文件已更新",
      description: "本次未写入。可保留外部改动，请重新预览并确认。",
    };
  if (code === "stale")
    return {
      title: "当前配置有冲突",
      description: "本次未写入。请先核对当前配置，再重新预览并确认。",
    };
  return null;
}

function codexRouteRequired(plan: ChangePlan | null) {
  const select =
    "切换已保存的配置，请在“路由”中选“路由到此供应商”，或在“聚合”中选“设为默认供应商”。";
  const save = "保存快速配置前，请在“直连”中选“回到直连”，再重新预览。";
  // A refused preview has no plan yet, so show both available paths.
  const guidance = !plan
    ? select + save
    : plan.operation === "codex_provider_switch"
      ? select
      : plan.operation === "codex_provider_upsert_and_switch"
        ? save
        : null;
  if (!guidance) return null;
  return {
    mode: "blocked" as const,
    tone: "warning" as const,
    title: "请先检查 Codex 连接模式",
    description: "请关闭提示，在“模型”中打开 Codex 的“连接模式”。" + guidance,
    statusLabel: "未更改",
  };
}

export function createApplyViewModel(
  plan: ChangePlan | null,
  job: ChangeJobSnapshot | null,
  {
    busy,
    error,
    reconciliation,
    admissionUnknown = false,
    nowMs = Date.now(),
  }: ViewOptions,
): ApplyPresentation {
  const authoritativeNoChange =
    !admissionUnknown && !job && isAuthoritativeNoChangeError(error);
  const routeRequired =
    !job && !admissionUnknown && error?.code === "proxy_route_required"
      ? codexRouteRequired(plan)
      : null;
  const expired = plan ? plan.expiresAt * 1000 <= nowMs : false;
  const drift = codexPreviewDrift(plan, error?.code);
  const mustRegenerate =
    !authoritativeNoChange &&
    !routeRequired &&
    (drift !== null ||
      expired ||
      plan?.status === "consumed" ||
      (error ? REGENERATE_ERRORS.has(error.code) : false));
  const credentialError = authoritativeNoChange
    ? null
    : describeChangePlanCredentialError(error?.code);
  const secretBlocked = credentialError !== null;

  const awaitingReconciliation =
    job &&
    reconciliation &&
    (job.status === "succeeded" || job.status === "warning") &&
    (reconciliation.status !== "confirmed" ||
      reconciliation.jobId !== job.jobId ||
      reconciliation.revision !== job.revision);
  const base = awaitingReconciliation
    ? {
        mode: "unknown" as const,
        tone: "unknown" as const,
        title:
          reconciliation.status === "unconfirmed"
            ? "当前配置待确认"
            : "正在核对当前配置",
        description:
          reconciliation.status === "unconfirmed"
            ? "无法确认保存结果。请重新打开页面并检查当前配置。"
            : "正在读取模型来源，核对完成后才会显示保存结果。",
        statusLabel: "待确认",
      }
    : job
      ? terminalPresentation(job)
      : authoritativeNoChange
        ? {
            mode: "preview" as const,
            tone: "neutral" as const,
            title: "当前配置已一致",
            description: "当前设置已与目标一致，无需再次写入配置文件。",
            statusLabel: "无净变化",
          }
        : secretBlocked
          ? {
              mode: "blocked" as const,
              tone: "warning" as const,
              title: credentialError.title,
              description: credentialError.description,
              statusLabel: credentialError.statusLabel,
            }
          : mustRegenerate
            ? {
                mode: "regenerate" as const,
                tone: "warning" as const,
                title: drift?.title ?? "预览已过期",
                description: drift?.description ?? "请重新生成预览后再确认。",
                statusLabel: "需要更新预览",
              }
            : error
              ? fallbackErrorPresentation(error.code)
              : {
                  mode: "preview" as const,
                  tone: "neutral" as const,
                  title: "确认配置更改",
                  description: "确认后将自动备份并写入以下设置。",
                  statusLabel: "待确认",
                };

  const steps = (job?.steps ?? []).map((step, index) => ({
    key: `${step.kind}-${String(index)}`,
    label: STEP_LABELS[step.kind],
    detail: STEP_STATUS_LABELS[step.status],
    status: stepStatus(step.status),
    current: step.status === "running" || step.status === "compensating",
  }));

  const resources = (job?.resources ?? []).map(resourcePresentation);
  const canConfirm =
    !admissionUnknown &&
    !authoritativeNoChange &&
    !!plan &&
    !job &&
    !busy &&
    !error &&
    !expired &&
    plan.status === "ready" &&
    plan.secretCapability === "no_new_credential_material";

  const switching = plan?.operation === "codex_provider_switch";
  const unknown = {
    mode: "unknown" as const,
    tone: "unknown" as const,
    title: switching ? "无法确认本次切换是否已开始" : "还没确认保存结果",
    description: switching
      ? "已暂停后续更改。请先查看本次结果，再重新打开 FyAgent 检查配置。"
      : "请先查看本次结果，避免重复保存。",
    statusLabel: "待确认",
  };
  return {
    ...(admissionUnknown ? unknown : (routeRequired ?? base)),
    usageEvidenceCopy:
      job &&
      (job.status === "succeeded" || job.status === "warning") &&
      job.usageEvidence === "not_observed"
        ? "配置已保存，但尚未在目标应用中测试。请新建会话检查。"
        : null,
    plan,
    preview:
      plan && !authoritativeNoChange && !routeRequired
        ? createPreviewModel(plan)
        : null,
    partialTruth: projectPartialTruth(job),
    steps,
    resources,
    canConfirm,
    canRegenerate:
      !admissionUnknown &&
      !job &&
      !authoritativeNoChange &&
      (mustRegenerate || secretBlocked),
    regenerateLabel: mustRegenerate
      ? "重新生成预览"
      : (credentialError?.retryLabel ?? "重新生成预览"),
    credentialAction:
      !admissionUnknown && !job && !authoritativeNoChange && credentialError
        ? credentialError.action
        : null,
    confirmLabel: busy ? "正在应用…" : "应用更改",
  };
}
