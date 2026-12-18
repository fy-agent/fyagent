import {
  parseMigrationError,
  RESTORE_STAGE_LABELS,
  type RestoreAttempt,
  type RestoreRequest,
} from "../../shared/features/session-migration";

export interface SessionFailureFeedback {
  code?: string;
  phase: string;
  message: string;
  writeSummary: string;
  nextStep: string;
}

const SOURCE_CODES = new Set([
  "sourceUnreadable",
  "sourceTooLarge",
  "sessionNotFound",
  "session_not_found",
]);
const EXTRACTION_CODES = new Set([
  "extractionRuleUnavailable",
  "extractionRuleVersionMismatch",
  "finalAnswerIndeterminate",
  "runtimeInjectionUnclassified",
]);

// The invocation boundary proves whether the target writer was called. Error
// codes select copy within read-only operations; they never prove write safety.
export function readFailureFeedback(
  error: unknown,
  operation: "source" | "package" | "extraction" | "selection",
): SessionFailureFeedback {
  const parsed = parseMigrationError(error);
  return {
    code: parsed.code,
    phase:
      operation === "selection"
        ? "文件或目录选择"
        : SOURCE_CODES.has(parsed.code) || operation === "source"
          ? "源读取"
          : EXTRACTION_CODES.has(parsed.code) || operation === "extraction"
            ? "会话提取"
            : "迁移包校验",
    message: parsed.message,
    writeSummary: "未调用目标恢复，未写入目标会话。",
    nextStep: "草稿已保留。检查文件、编码或客户端版本，修正后重试同一动作。",
  };
}

// Rejections `restore_package` returns before any receipt is committed: the
// capability/writer gate, workspace and store resolution, package reading,
// selection and identity checks run before `claim_batch`, and claim-time
// conflicts roll back its single transaction. Errors that can follow a claim
// (`receiptStoreFailed`, `attemptNotFound`) or describe a write stay out.
const PRE_CLAIM_RESTORE_REJECTION_CODES: ReadonlySet<string> = new Set([
  "targetDirectoryNotFound",
  "providerMismatch",
  "providerNotInstalled",
  "providerVersionUnsupported",
  "capabilityProbeFailed",
  "targetStoreUnidentified",
  "sourceSnapshotConflict",
  "packageMalformed",
  "packageSchemaUnsupported",
  "packageUnknownField",
  "packageTooLarge",
  "jsonTooDeep",
  "messageTooLarge",
  "tooManyMessages",
  "sessionTooLarge",
  "tooManySessions",
  "extractionRuleUnavailable",
  "identityFieldInvalid",
]);

const PRE_CLAIM_NEXT_STEPS: Readonly<Record<string, string>> = {
  targetDirectoryNotFound:
    "点击「选择目录」选择当前电脑上的工作区，再确认恢复。",
  sourceSnapshotConflict: "可改选「另存为新副本」后再确认恢复。",
  providerMismatch: "请选择与会话来源相同的目标软件后再确认恢复。",
  providerNotInstalled: "请先安装目标软件后再确认恢复。",
  providerVersionUnsupported: "请将目标软件更新到已支持的版本后再确认恢复。",
  capabilityProbeFailed: "请检查目标软件的安装与运行状态后再确认恢复。",
  targetStoreUnidentified: "请检查目标软件的安装状态后再确认恢复。",
};

const PRE_CLAIM_RETRY_NEXT_STEPS: Readonly<Record<string, string>> = {
  targetDirectoryNotFound:
    "该次恢复绑定的工作区目录已不存在。恢复该目录后可点击「重试同一恢复」，或点击「完成」关闭并重新导入以选择新目录。",
  sourceSnapshotConflict:
    "请点击「完成」关闭并重新导入，改选「另存为新副本」后再恢复。",
  providerMismatch:
    "请点击「完成」关闭并重新导入，再选择与会话来源相同的目标软件。",
  providerNotInstalled: "请先安装目标软件后再点击「重试同一恢复」。",
  providerVersionUnsupported:
    "请将目标软件更新到已支持的版本后再点击「重试同一恢复」。",
  capabilityProbeFailed:
    "请检查目标软件的安装与运行状态后再点击「重试同一恢复」。",
  targetStoreUnidentified:
    "请检查目标软件的安装状态后再点击「重试同一恢复」，或点击「完成」关闭后重新导入。",
};

export function isPreClaimRestoreCode(code: string | undefined): boolean {
  return code !== undefined && PRE_CLAIM_RESTORE_REJECTION_CODES.has(code);
}

export function isPreClaimRestoreRejection(error: unknown): boolean {
  return isPreClaimRestoreCode(parseMigrationError(error).code);
}

export function preClaimRestoreFeedback(
  error: unknown,
  options?: { isRetry?: boolean },
): SessionFailureFeedback {
  const parsed = parseMigrationError(error);
  const isRetry = Boolean(options?.isRetry);
  const nextSteps = isRetry ? PRE_CLAIM_RETRY_NEXT_STEPS : PRE_CLAIM_NEXT_STEPS;
  return {
    code: parsed.code,
    phase: "恢复前检查未通过",
    message: parsed.message,
    writeSummary: "本次未写入任何会话。",
    nextStep:
      nextSteps[parsed.code] ??
      (isRetry
        ? "请点击「完成」关闭后重新选择会话包并导入。"
        : "请点击「上一步」重新选择会话包，或修正后再确认恢复。"),
  };
}

export function unresolvedRestoreFeedback(
  error: unknown,
): SessionFailureFeedback {
  return {
    phase: "目标恢复调用 · 未收到完整结果",
    message: parseMigrationError(error).message,
    writeSummary: "本次选择的目标会话写入结果待核对，可能存在部分写入。",
    nextStep:
      "草稿与本次请求已保留。请先重新核对导入结果；结果核对完成前不要再次写入或另存副本。",
  };
}

// Persisted local system stage is the authority. Failed is emitted only after
// positive no-side-effect evidence. Its historical failure phase is unavailable;
// an allocated ID, lastError or user attestation does not supply that phase.
export function restoreAttemptFeedback(
  attempt: RestoreAttempt,
): SessionFailureFeedback {
  const message = attempt.lastError
    ? parseMigrationError(attempt.lastError).message
    : "";
  switch (attempt.stage) {
    case "packageVerified":
      return {
        phase: "迁移包已核验",
        message,
        writeSummary: "尚未进入目标写入。",
        nextStep: "重新核对导入结果后再继续，不重复创建副本。",
      };
    case "nativeWritten":
      return {
        phase: "目标读回",
        message,
        writeSummary: "已写入目标会话，完整历史尚未通过目标读回。",
        nextStep: "请重新校验或重新核对导入结果，不要重复写入。",
      };
    case "nativeReadbackVerified":
    case "targetOpened":
    case "restartReadbackVerified":
    case "nextTurnRequestVerified":
    case "nextTurnReplyVerified":
      return {
        phase: RESTORE_STAGE_LABELS[attempt.stage],
        message,
        writeSummary: "已写入，目标完整历史已通过系统读回。",
        nextStep: "可打开目标软件继续对话。",
      };
    case "failed":
      return {
        phase: "恢复失败 · 失败阶段未记录",
        message,
        writeSummary: "本次未向目标位置写入会话记录。",
        nextStep:
          "所选会话均未写入目标位置时可直接重试；已有会话完成导入或结果待核对时不会重复导入。",
      };
    case "nativeWritePending":
      return {
        phase: "目标写入处理中",
        message,
        writeSummary: "已进入目标写入调用，结果待核对。",
        nextStep: "等待并重新核对导入结果，不重复提交。",
      };
    case "ambiguous":
    case "needsReconciliation":
      return {
        phase: "导入结果核对",
        message,
        writeSummary: "目标会话完整写入状态待核对，可能存在部分写入。",
        nextStep: "请先重新核对导入结果与目标会话列表，禁止盲目重试。",
      };
  }
}

export function hasUnconfirmedRestore(attempts: RestoreAttempt[]): boolean {
  return (
    attempts.length === 0 ||
    attempts.some((attempt) =>
      [
        "ambiguous",
        "needsReconciliation",
        "nativeWritePending",
        "packageVerified",
        "nativeWritten",
      ].includes(attempt.stage),
    )
  );
}

// A defaultImport that finds its slot occupied returns that slot's existing
// row (another request ID) instead of claiming a new one. Such a row answers
// this request; it never authorizes a retry (see `canRetryRestoreRequest`).
export function isCoveredByRestoreRequest(
  attempt: RestoreAttempt,
  request: RestoreRequest,
): boolean {
  if (attempt.requestId === request.requestId) return true;
  return (
    request.requestKind === "defaultImport" &&
    attempt.requestKind === "defaultImport" &&
    Boolean(attempt.idempotencySlot) &&
    attempt.targetProviderId === request.targetProviderId &&
    request.snapshotIds.includes(attempt.snapshotId)
  );
}

// Rows answering one request: its own rows first, and the covering default-slot
// row only for a snapshot that has no row of its own and uniquely identifies
// one target store. Multiple default-slot rows across different target stores
// fail closed rather than guessing which store the lost request targeted.
export function receiptsForRestoreRequest(
  receipts: RestoreAttempt[],
  request: RestoreRequest,
): RestoreAttempt[] {
  const ownRows = receipts.filter(
    (attempt) => attempt.requestId === request.requestId,
  );
  if (request.requestKind !== "defaultImport") {
    return ownRows;
  }

  const ownSnapshots = new Set(ownRows.map((attempt) => attempt.snapshotId));
  const ownStoreIds = new Set(ownRows.map((attempt) => attempt.targetStoreId));
  if (ownStoreIds.size > 1) {
    return ownRows;
  }
  const knownStoreId =
    ownStoreIds.size === 1 ? ownRows[0].targetStoreId : undefined;

  const missingSnapshots = Array.from(new Set(request.snapshotIds)).filter(
    (snapshotId) => !ownSnapshots.has(snapshotId),
  );
  if (missingSnapshots.length === 0) {
    return ownRows;
  }

  const foreignMatches: RestoreAttempt[] = [];
  const foreignStoreIds = new Set<string>();
  for (const snapshotId of missingSnapshots) {
    const candidates = receipts.filter(
      (attempt) =>
        attempt.requestId !== request.requestId &&
        attempt.requestKind === "defaultImport" &&
        Boolean(attempt.idempotencySlot) &&
        attempt.targetProviderId === request.targetProviderId &&
        attempt.snapshotId === snapshotId &&
        (knownStoreId === undefined || attempt.targetStoreId === knownStoreId),
    );
    if (candidates.length !== 1) {
      continue;
    }
    foreignMatches.push(candidates[0]);
    foreignStoreIds.add(candidates[0].targetStoreId);
  }

  if (foreignStoreIds.size > 1) {
    return ownRows;
  }

  return [...ownRows, ...foreignMatches];
}

export function canRetryRestoreRequest(
  attempts: RestoreAttempt[],
  request: RestoreRequest | null,
): boolean {
  if (!request) return false;
  const { requestId, snapshotIds, targetProviderId, requestKind } = request;
  // Workspace normalization is native-owned. Replay the frozen original
  // request; the persisted fingerprint validates its canonical workspace.
  return (
    Boolean(requestId) &&
    snapshotIds.length > 0 &&
    attempts.length > 0 &&
    attempts.every(
      (attempt) =>
        attempt.requestId === requestId &&
        attempt.targetProviderId === targetProviderId &&
        attempt.requestKind === requestKind &&
        snapshotIds.includes(attempt.snapshotId) &&
        attempt.stage === "failed",
    ) &&
    snapshotIds.every((id) =>
      attempts.some((attempt) => attempt.snapshotId === id),
    )
  );
}
