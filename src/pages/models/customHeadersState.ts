import {
  DEFAULT_AUTH_CONFLICT_HEADERS,
  HEADER_CREDENTIAL_REF_REGEX,
  HEADER_ENV_VAR_REGEX,
  HEADER_NAME_RFC7230_REGEX,
  HEADER_ROW_ID_REGEX,
  MAX_HEADER_RULES,
  MAX_HEADER_VALUE_BYTES,
  RESERVED_TRANSPORT_HEADERS,
  hasHeaderControlChars,
  isSensitiveHeaderName,
  normalizeHttpOrigin,
  parseHeaderError,
  utf8ByteLength,
  type HeaderCredentialStore,
  type HeaderDraft,
  type HeaderError,
  type HeaderOriginAuthorization,
  type HeaderRuleInput,
  type HeaderRuleState,
  type HeaderSummary,
} from "../../shared/features/provider-headers";

export type HeaderRowSourceKind = "literal" | "credential" | "env";

export interface EditableHeaderRow {
  readonly id: string;
  readonly name: string;
  readonly sourceKind: HeaderRowSourceKind;
  readonly value: string;
  readonly refId: string;
  readonly variable: string;
  readonly userMarkedSensitive: boolean;
  readonly summarySensitive: boolean;
  readonly boundNameLower: string | null;
  readonly boundRefId: string | null;
  readonly summaryState: HeaderRuleState | null;
  readonly boundOrigin: string;
}

export interface HeaderRowErrors {
  readonly name?: string;
  readonly value?: string;
  readonly general?: string;
}

export interface OriginAuthorizationState {
  readonly currentOrigin: string | null;
  readonly savedOrigin: string;
  readonly originChanged: boolean;
  readonly isHttpsDowngrade: boolean;
  readonly requiredRowIds: readonly string[];
  readonly pendingRowIds: readonly string[];
  readonly authorizedForOrigin: readonly HeaderOriginAuthorization[];
}

export type HeaderValidationResult =
  | { readonly ok: true }
  | {
      readonly ok: false;
      readonly rowErrors: Readonly<Record<string, HeaderRowErrors>>;
      readonly summaryError?: string;
      readonly firstErrorRowId?: string;
      readonly originConfirmationPending?: boolean;
    };

export type HeaderErrorRecoveryAction =
  | "refresh_preview"
  | "recheck_state"
  | "retry_credentials"
  | "authorize_origin"
  | "confirm_plaintext"
  | "edit_row"
  | "none";

export interface HeaderErrorPresentation {
  readonly title: string;
  readonly description: string;
  readonly action: HeaderErrorRecoveryAction;
}

let fallbackIdCounter = 0;

export function createStableHeaderRowId(
  existingIds: readonly string[],
): string {
  const existing = new Set(existingIds);
  for (let attempt = 0; attempt < 16; attempt += 1) {
    let candidate: string;
    if (
      typeof crypto !== "undefined" &&
      typeof crypto.randomUUID === "function"
    ) {
      candidate = `hdr_${crypto.randomUUID().replace(/-/gu, "").slice(0, 16)}`;
    } else {
      fallbackIdCounter += 1;
      candidate = `hdr_${Date.now().toString(36)}_${fallbackIdCounter.toString(36)}`;
    }
    if (HEADER_ROW_ID_REGEX.test(candidate) && !existing.has(candidate)) {
      return candidate;
    }
  }
  fallbackIdCounter += 1;
  return `hdr_row_${fallbackIdCounter.toString(36)}`;
}

export function createEmptyHeaderRow(
  existingIds: readonly string[],
): EditableHeaderRow {
  return {
    id: createStableHeaderRowId(existingIds),
    name: "",
    sourceKind: "literal",
    value: "",
    refId: "",
    variable: "",
    userMarkedSensitive: false,
    summarySensitive: false,
    boundNameLower: null,
    boundRefId: null,
    summaryState: null,
    boundOrigin: "",
  };
}

export function editableRowsFromSummary(
  summary: HeaderSummary,
): EditableHeaderRow[] {
  return summary.rules.map((rule) => {
    const isCredential = rule.source.kind === "credential";
    return {
      id: rule.id,
      name: rule.name,
      sourceKind: rule.source.kind,
      value: rule.source.kind === "literal" ? rule.source.value : "",
      refId: rule.source.kind === "credential" ? rule.source.refId : "",
      variable: rule.source.kind === "env" ? rule.source.variable : "",
      userMarkedSensitive: rule.sensitive,
      summarySensitive: rule.sensitive,
      boundNameLower: isCredential ? rule.name.trim().toLowerCase() : null,
      boundRefId: rule.source.kind === "credential" ? rule.source.refId : null,
      summaryState: rule.state,
      boundOrigin: summary.origin,
    };
  });
}

export function isRowSensitive(row: EditableHeaderRow): boolean {
  return (
    row.summarySensitive ||
    row.sourceKind === "credential" ||
    row.userMarkedSensitive ||
    isSensitiveHeaderName(row.name)
  );
}

export function canRestoreBoundCredential(row: EditableHeaderRow): boolean {
  return (
    row.boundRefId !== null &&
    row.boundNameLower !== null &&
    row.name.trim().toLowerCase() === row.boundNameLower &&
    HEADER_CREDENTIAL_REF_REGEX.test(row.boundRefId)
  );
}

export function updateHeaderRowName(
  row: EditableHeaderRow,
  nextName: string,
): EditableHeaderRow {
  const nextLower = nextName.trim().toLowerCase();
  const nameChangedFromBound =
    row.boundNameLower !== null && nextLower !== row.boundNameLower;

  if (row.sourceKind === "credential" && nameChangedFromBound) {
    return {
      ...row,
      name: nextName,
      sourceKind: "literal",
      value: "",
      refId: "",
      userMarkedSensitive: true,
      summarySensitive: false,
      boundNameLower: null,
      boundRefId: null,
      summaryState: null,
    };
  }

  if (nameChangedFromBound) {
    return {
      ...row,
      name: nextName,
      boundNameLower: null,
      boundRefId: null,
      summaryState: null,
    };
  }

  return {
    ...row,
    name: nextName,
  };
}

export function switchHeaderRowSource(
  row: EditableHeaderRow,
  nextKind: HeaderRowSourceKind,
): EditableHeaderRow {
  if (nextKind === row.sourceKind) return row;
  if (nextKind === "credential") {
    if (!canRestoreBoundCredential(row)) {
      return row;
    }
    return {
      ...row,
      sourceKind: "credential",
      refId: row.boundRefId!,
      value: "",
      variable: "",
      userMarkedSensitive: true,
    };
  }
  if (nextKind === "env") {
    return {
      ...row,
      sourceKind: "env",
      value: "",
      refId: "",
      summaryState: null,
    };
  }
  return {
    ...row,
    sourceKind: "literal",
    refId: "",
    variable: "",
    userMarkedSensitive:
      row.userMarkedSensitive ||
      row.summarySensitive ||
      isSensitiveHeaderName(row.name),
    summaryState: null,
  };
}

export function getOriginAuthorizationState(
  rows: readonly EditableHeaderRow[],
  savedOrigin: string,
  currentBaseUrl: string,
  authorizedByRowId: Readonly<Record<string, string>>,
  backendRequiredRowIds?: ReadonlySet<string>,
): OriginAuthorizationState {
  const currentOrigin = normalizeHttpOrigin(currentBaseUrl);
  const originChanged = Boolean(
    savedOrigin && currentOrigin && savedOrigin !== currentOrigin,
  );
  const isHttpsDowngrade = Boolean(
    savedOrigin.startsWith("https://") && currentOrigin?.startsWith("http://"),
  );

  const requiredRowIds: string[] = [];
  const pendingRowIds: string[] = [];
  const authorizedForOrigin: HeaderOriginAuthorization[] = [];

  for (const row of rows) {
    const boundOriginChanged = Boolean(
      row.boundOrigin && currentOrigin && row.boundOrigin !== currentOrigin,
    );
    const requiresAuth = Boolean(
      (originChanged && boundOriginChanged && isRowSensitive(row)) ||
        backendRequiredRowIds?.has(row.id),
    );
    if (!requiresAuth) continue;

    requiredRowIds.push(row.id);
    if (currentOrigin && authorizedByRowId[row.id] === currentOrigin) {
      authorizedForOrigin.push({ id: row.id, origin: currentOrigin });
    } else {
      pendingRowIds.push(row.id);
    }
  }

  return {
    currentOrigin,
    savedOrigin,
    originChanged,
    isHttpsDowngrade,
    requiredRowIds,
    pendingRowIds,
    authorizedForOrigin,
  };
}

export function validateEditableHeaderRows(
  rows: readonly EditableHeaderRow[],
  context: {
    readonly savedOrigin: string;
    readonly currentBaseUrl: string;
    readonly authorizedByRowId: Readonly<Record<string, string>>;
    readonly backendRequiredRowIds?: ReadonlySet<string>;
  },
): HeaderValidationResult {
  const rowErrors: Record<string, HeaderRowErrors> = {};
  let summaryError: string | undefined;

  if (rows.length > MAX_HEADER_RULES) {
    summaryError = `自定义请求头最多支持 ${String(MAX_HEADER_RULES)} 条，请先删除多余项。`;
  }

  const seenNames = new Map<string, string[]>();
  const seenIds = new Set<string>();

  for (const row of rows) {
    let nameError: string | undefined;
    let valueError: string | undefined;
    let generalError: string | undefined;

    if (!HEADER_ROW_ID_REGEX.test(row.id) || seenIds.has(row.id)) {
      generalError = "该行标识异常，请删除后重新添加。";
    } else {
      seenIds.add(row.id);
    }

    const rawName = row.name;
    const trimmedName = rawName.trim();
    if (hasHeaderControlChars(rawName)) {
      nameError = "请求头名称不能包含换行或控制字符。";
    } else if (!trimmedName) {
      nameError = "请输入请求头名称。";
    } else if (
      trimmedName.length > 256 ||
      !HEADER_NAME_RFC7230_REGEX.test(trimmedName)
    ) {
      nameError = "请求头名称仅支持英文字母、数字及标准 HTTP 符号。";
    } else {
      const lower = trimmedName.toLowerCase();
      if (RESERVED_TRANSPORT_HEADERS.has(lower)) {
        nameError = `${trimmedName} 为保留传输头，不允许自定义。`;
      } else if (DEFAULT_AUTH_CONFLICT_HEADERS.has(lower)) {
        nameError = `${trimmedName} 与默认 API Key 认证头冲突，请使用上方 API Key 字段。`;
      } else {
        const list = seenNames.get(lower) ?? [];
        list.push(row.id);
        seenNames.set(lower, list);
      }
    }

    if (row.sourceKind === "literal") {
      if (hasHeaderControlChars(row.value)) {
        valueError = "请求头值不能包含换行或控制字符。";
      } else if (row.value.trim().length === 0) {
        valueError = "请输入请求头值。";
      } else if (utf8ByteLength(row.value) > MAX_HEADER_VALUE_BYTES) {
        valueError = `请求头值不能超过 ${String(MAX_HEADER_VALUE_BYTES)} 字节。`;
      }
    } else if (row.sourceKind === "credential") {
      if (
        !HEADER_CREDENTIAL_REF_REGEX.test(row.refId) ||
        !canRestoreBoundCredential(row) ||
        row.refId !== row.boundRefId
      ) {
        valueError = "凭据引用已失效，请点击「更换值」重新填写或删除此项。";
      } else if (row.summaryState === "missing") {
        valueError = "已关联凭据缺失，请点击「更换值」重新填写或删除此项。";
      } else if (row.summaryState === "locked") {
        valueError = "凭据存储已锁定，请先解锁并重试读取，或点击「更换值」。";
      } else if (row.summaryState === "unavailable") {
        valueError = "暂无法读取该凭据，请重试读取或点击「更换值」。";
      }
    } else {
      const rawVar = row.variable;
      const trimmedVar = rawVar.trim();
      if (hasHeaderControlChars(rawVar)) {
        valueError = "环境变量名不能包含换行或控制字符。";
      } else if (!trimmedVar) {
        valueError = "请输入环境变量名。";
      } else if (!HEADER_ENV_VAR_REGEX.test(trimmedVar)) {
        valueError =
          "环境变量名仅支持英文字母、数字和下划线，且不能以数字开头。";
      }
    }

    if (nameError || valueError || generalError) {
      rowErrors[row.id] = {
        ...(nameError ? { name: nameError } : {}),
        ...(valueError ? { value: valueError } : {}),
        ...(generalError ? { general: generalError } : {}),
      };
    }
  }

  for (const [, duplicateIds] of seenNames) {
    if (duplicateIds.length <= 1) continue;
    for (const id of duplicateIds) {
      const row = rows.find((item) => item.id === id);
      const displayName = row?.name.trim() || "该请求头";
      rowErrors[id] = {
        ...rowErrors[id],
        name: `请求头名称「${displayName}」重复（不区分大小写）。`,
      };
    }
  }

  const originState = getOriginAuthorizationState(
    rows,
    context.savedOrigin,
    context.currentBaseUrl,
    context.authorizedByRowId,
    context.backendRequiredRowIds,
  );
  let originConfirmationPending = false;
  if (originState.pendingRowIds.length > 0) {
    originConfirmationPending = true;
    for (const rowId of originState.pendingRowIds) {
      rowErrors[rowId] = {
        ...rowErrors[rowId],
        general:
          "服务地址已变更，请先勾选授权将此敏感请求头发送给新地址，或删除此项。",
      };
    }
    summaryError ??=
      "服务地址已变更，敏感自定义请求头已暂停发送。请逐项授权给新地址或删除后再继续。";
  }

  const firstErrorRowId = rows.find((row) => Boolean(rowErrors[row.id]))?.id;
  if (summaryError || firstErrorRowId) {
    return {
      ok: false,
      rowErrors,
      ...(summaryError ? { summaryError } : {}),
      ...(firstErrorRowId ? { firstErrorRowId } : {}),
      ...(originConfirmationPending ? { originConfirmationPending: true } : {}),
    };
  }
  return { ok: true };
}

export function buildHeaderDraft(input: {
  readonly providerId: string;
  readonly expectedVersion: number;
  readonly rows: readonly EditableHeaderRow[];
  readonly authorizedForOrigin: readonly HeaderOriginAuthorization[];
  readonly credentialStore: HeaderCredentialStore;
}): HeaderDraft {
  const rules: HeaderRuleInput[] = input.rows.map((row) => {
    const name = row.name.trim();
    const source: HeaderRuleInput["source"] =
      row.sourceKind === "credential"
        ? { kind: "credential", refId: row.refId }
        : row.sourceKind === "env"
          ? { kind: "env", variable: row.variable.trim() }
          : { kind: "literal", value: row.value };
    return {
      id: row.id,
      name,
      source,
      ...(row.userMarkedSensitive ? { userMarkedSensitive: true } : {}),
    };
  });

  return {
    target: "codex",
    providerId: input.providerId,
    expectedVersion: input.expectedVersion,
    rules,
    ...(input.authorizedForOrigin.length > 0
      ? { authorizedForOrigin: [...input.authorizedForOrigin] }
      : {}),
    ...(input.credentialStore === "localVault"
      ? { credentialStore: "localVault" }
      : {}),
  };
}

export function createUuidV4Lower(): string {
  if (
    typeof crypto !== "undefined" &&
    typeof crypto.randomUUID === "function"
  ) {
    return crypto.randomUUID().toLowerCase();
  }
  const bytes = new Uint8Array(16);
  if (
    typeof crypto !== "undefined" &&
    typeof crypto.getRandomValues === "function"
  ) {
    crypto.getRandomValues(bytes);
  } else {
    for (let i = 0; i < bytes.length; i += 1) {
      bytes[i] = Math.floor(Math.random() * 256);
    }
  }
  bytes[6] = (bytes[6]! & 0x0f) | 0x40;
  bytes[8] = (bytes[8]! & 0x3f) | 0x80;
  const hex = Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join(
    "",
  );
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

export function describeHeaderError(
  error: HeaderError,
  rowName?: string,
): HeaderErrorPresentation {
  const rowPrefix = rowName ? `请求头「${rowName}」：` : "";
  switch (error.code) {
    case "unsupported_client":
      return {
        title: "当前客户端暂不支持自定义请求头",
        description:
          "自定义请求头目前仅支持 Codex，不会静默忽略或通过本地代理代填。",
        action: "none",
      };
    case "origin_confirmation_required":
      return {
        title: "服务地址已变更，需重新授权敏感请求头",
        description: `${rowPrefix}已暂停向新地址发送敏感请求头。请逐项授权给新地址，或先删除不需要的项。`,
        action: "authorize_origin",
      };
    case "stale":
    case "version_conflict":
    case "concurrent_modification":
      return {
        title: "配置已更新，需要刷新预览",
        description:
          "检测到配置已有最新变动，当前草稿已保留。请刷新预览并确认后再保存。",
        action: "refresh_preview",
      };
    case "preview_expired":
    case "preview_not_found":
    case "preview_required":
    case "repreview_required":
    case "invalid_preview":
      return {
        title: "保存预览已失效",
        description:
          "当前草稿已保留。请重新生成预览并逐项确认受影响的请求头后再保存。",
        action: "refresh_preview",
      };
    case "unknown":
      return {
        title: "无法确认本次保存结果",
        description:
          "为避免覆盖现有配置或重复写入，已暂停继续保存。当前草稿已保留，请先重新读取当前状态。",
        action: "recheck_state",
      };
    case "plaintext_confirmation_required":
      return {
        title: "需逐项确认明文写入项",
        description:
          "请先勾选确认所有需以明文写入 Codex config.toml 的敏感请求头。",
        action: "confirm_plaintext",
      };
    case "external_redirect_risk_confirmation_required":
    case "redirect_risk_confirmation_required":
      return {
        title: "需确认跨域转发风险",
        description:
          "请先勾选确认已了解 Codex 在跨域跳转时可能转发自定义请求头的风险。",
        action: "confirm_plaintext",
      };
    case "credential_missing":
    case "missing_credential":
      return {
        title: "关联凭据缺失",
        description: `${rowPrefix}对应请求头的已存凭据不存在，请点击「更换值」重新填写或删除此项。`,
        action: "edit_row",
      };
    case "credential_locked":
    case "vault_locked":
      return {
        title: "凭据存储已锁定",
        description: `${rowPrefix}请先解锁系统凭据库或本地加密口令仓，再点击「重试凭据读取」。`,
        action: "retry_credentials",
      };
    case "credential_denied":
      return {
        title: "无权读取关联凭据",
        description: `${rowPrefix}请核对凭据库的访问权限，允许访问后重试读取。`,
        action: "retry_credentials",
      };
    case "credential_unavailable":
    case "credential_store_unavailable":
    case "local_vault_unavailable":
      return {
        title: "凭据存储暂不可用",
        description: `${rowPrefix}当前无法访问所选凭据存储，请重试读取或切换存储方式。`,
        action: "retry_credentials",
      };
    case "invalid_credential_ref":
    case "credential_ref_mismatch":
      return {
        title: "凭据引用与当前项不匹配",
        description: `${rowPrefix}原有凭据引用仅绑定原连接与原名称，请更换新值后重试。`,
        action: "edit_row",
      };
    case "environment_missing":
    case "env_var_missing":
    case "missing_env_var":
      return {
        title: "环境变量未定义",
        description: `${rowPrefix}当前运行环境中未找到该环境变量，请先配置变量或改用直接填写。`,
        action: "edit_row",
      };
    case "invalid_environment":
    case "invalid_env_var":
    case "invalid_env_variable":
      return {
        title: "环境变量名无效",
        description: `${rowPrefix}请检查环境变量名，仅支持字母、数字与下划线。`,
        action: "edit_row",
      };
    case "reserved_header_name":
    case "reserved_header":
      return {
        title: "不允许设置保留传输头",
        description: `${rowPrefix}Host、Content-Length 等保留传输头不能自定义，请移除或更换名称。`,
        action: "edit_row",
      };
    case "duplicate_header_name":
    case "duplicate_header":
      return {
        title: "请求头名称重复",
        description: `${rowPrefix}请求头名称不区分大小写，请合并或删除重复项。`,
        action: "edit_row",
      };
    case "auth_header_conflict":
    case "default_auth_conflict":
      return {
        title: "与默认认证头冲突",
        description: `${rowPrefix}Authorization 与 x-api-key 已由 API Key 管理，请勿重复配置。`,
        action: "edit_row",
      };
    case "extension_conflict":
    case "image_extension_header_conflict":
    case "legacy_extension_conflict":
      return {
        title: "与内置生图扩展请求头冲突",
        description: `${rowPrefix}请核对自定义请求头和内置生图扩展的取值，统一后重新预览。`,
        action: "edit_row",
      };
    case "external_conflict":
      return {
        title: "与现有请求头配置冲突",
        description: `${rowPrefix}请核对配置文件中已有的请求头和服务地址，再重新预览。`,
        action: "edit_row",
      };
    case "external_header_conflict":
    case "unmanaged_header_conflict":
      return {
        title: "与外部手写请求头重名",
        description: `${rowPrefix}配置文件中已存在同名手写键，FyAgent 不会静默覆盖，请更改名称或先手动清理外部配置。`,
        action: "edit_row",
      };
    case "https_downgrade_blocked":
    case "insecure_downgrade":
    case "protocol_downgrade":
      return {
        title: "已阻断 HTTPS 降级跳转",
        description:
          "目标服务尝试从 HTTPS 降级至 HTTP，为防止敏感请求头明文泄露已中止请求。",
        action: "edit_row",
      };
    case "cross_origin_redirect_blocked":
    case "redirect_blocked":
      return {
        title: "已阻断跨域转发",
        description:
          "目标服务返回跨域重定向，未重新授权前不会向第三方地址发送敏感请求头。",
        action: "edit_row",
      };
    case "control_character_not_allowed":
    case "invalid_control_character":
      return {
        title: "请求头包含非法控制字符",
        description: `${rowPrefix}请移除换行符、制表符或其他控制字符后重试。`,
        action: "edit_row",
      };
    case "invalid_header_name":
      return {
        title: "请求头名称格式无效",
        description: `${rowPrefix}请仅使用标准 HTTP 名称字符（英文字母、数字和常见连字符）。`,
        action: "edit_row",
      };
    case "empty_header_value":
    case "invalid_header_value":
      return {
        title: "请求头值无效",
        description: `${rowPrefix}请填写非空且不含控制字符的请求头值。`,
        action: "edit_row",
      };
    case "header_value_too_long":
      return {
        title: "请求头值超出长度限制",
        description: `${rowPrefix}单条请求头值不能超过 2480 字节。`,
        action: "edit_row",
      };
    case "too_many_headers":
    case "max_headers_exceeded":
      return {
        title: "请求头数量超出上限",
        description: "最多支持 64 条自定义请求头，请精简后重试。",
        action: "edit_row",
      };
    case "invalid_origin":
    case "invalid_base_url":
      return {
        title: "服务地址无效",
        description:
          "请先填写有效的 HTTP(S) 服务地址后再配置或试调自定义请求头。",
        action: "edit_row",
      };
    default:
      return {
        title: "自定义请求头未能通过校验",
        description: `${rowPrefix}当前草稿已保留，请检查请求头配置后重试。`,
        action: "edit_row",
      };
  }
}

// The saved probe may also reject with generic provider errors. A read-only
// probe must never turn an unrelated failure into a save or approval notice.
export function savedProbeHeaderErrorTitle(cause: unknown): string | undefined {
  const error = parseHeaderError(cause);
  if (!error) return;
  switch (error.code) {
    case "credential_missing":
    case "missing_credential":
    case "credential_locked":
    case "vault_locked":
    case "credential_denied":
    case "credential_unavailable":
    case "credential_store_unavailable":
    case "local_vault_unavailable":
    case "environment_missing":
    case "env_var_missing":
    case "missing_env_var":
    case "invalid_environment":
    case "invalid_env_var":
    case "invalid_env_variable":
    case "unsupported_client":
      return describeHeaderError(error).title;
  }
}

export function headerSummaryStateLabel(state: HeaderRuleState): string {
  switch (state) {
    case "ready":
      return "已关联";
    case "missing":
      return "凭据缺失";
    case "locked":
      return "已锁定";
    case "unavailable":
      return "暂不可用";
  }
}
