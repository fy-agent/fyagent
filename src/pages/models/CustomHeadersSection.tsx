import { useId, useState } from "react";

import {
  MAX_HEADER_RULES,
  MAX_HEADER_VALUE_BYTES,
  isSensitiveHeaderName,
  utf8ByteLength,
  type HeaderCredentialStore,
  type HeaderError,
} from "../../shared/features/provider-headers";
import type { ProviderAppId } from "../../shared/features/types";
import { Button } from "../../shared/ui/Button";
import {
  Badge,
  Checkbox,
  InlineNotice,
  Input,
  SecretInput,
  Spinner,
} from "../../shared/ui/primitives";
import {
  canRestoreBoundCredential,
  describeHeaderError,
  getOriginAuthorizationState,
  headerSummaryStateLabel,
  isRowSensitive,
  switchHeaderRowSource,
  updateHeaderRowName,
  type EditableHeaderRow,
  type HeaderRowErrors,
} from "./customHeadersState";

export type CustomHeadersLoadState =
  | "idle"
  | "loading"
  | "ready"
  | "error"
  | "native_only";

export interface CustomHeadersSectionProps {
  readonly app: ProviderAppId;
  readonly baseUrl: string;
  readonly rows: readonly EditableHeaderRow[];
  readonly summaryOrigin: string;
  readonly loadState: CustomHeadersLoadState;
  readonly loadError: HeaderError | null;
  readonly rowErrors: Readonly<Record<string, HeaderRowErrors>>;
  readonly summaryError: string | null;
  readonly authorizedByRowId: Readonly<Record<string, string>>;
  readonly backendOriginRequiredRowIds?: ReadonlySet<string>;
  readonly credentialStore: HeaderCredentialStore;
  readonly disabled: boolean;
  readonly retryingCredentials?: boolean;
  readonly forceExpanded?: boolean;
  readonly draftTrialSlot?: React.ReactNode;
  readonly onAddRow: () => void;
  readonly onUpdateRow: (row: EditableHeaderRow) => void;
  readonly onRemoveRow: (rowId: string) => void;
  readonly onToggleOriginAuth: (
    rowId: string,
    origin: string,
    authorized: boolean,
  ) => void;
  readonly onCredentialStoreChange: (store: HeaderCredentialStore) => void;
  readonly onReload: () => void;
  readonly onRetryCredentials: () => void;
}

const APP_DISPLAY_NAMES: Readonly<Record<ProviderAppId, string>> = {
  claude: "Claude Code",
  codex: "Codex",
  grokbuild: "Grok Build",
};

export function CustomHeadersSection({
  app,
  baseUrl,
  rows,
  summaryOrigin,
  loadState,
  loadError,
  rowErrors,
  summaryError,
  authorizedByRowId,
  backendOriginRequiredRowIds,
  credentialStore,
  disabled,
  retryingCredentials = false,
  forceExpanded = false,
  draftTrialSlot,
  onAddRow,
  onUpdateRow,
  onRemoveRow,
  onToggleOriginAuth,
  onCredentialStoreChange,
  onReload,
  onRetryCredentials,
}: CustomHeadersSectionProps) {
  const sectionId = useId();
  const [userExpanded, setUserExpanded] = useState<boolean | null>(null);
  const [prevForceExpanded, setPrevForceExpanded] = useState(forceExpanded);
  if (forceExpanded !== prevForceExpanded) {
    setPrevForceExpanded(forceExpanded);
    if (forceExpanded) {
      setUserExpanded(true);
    }
  }

  const originState = getOriginAuthorizationState(
    rows,
    summaryOrigin,
    baseUrl,
    authorizedByRowId,
    backendOriginRequiredRowIds,
  );
  const hasRowIssues =
    Object.keys(rowErrors).length > 0 ||
    Boolean(summaryError) ||
    originState.pendingRowIds.length > 0 ||
    rows.some(
      (row) =>
        row.summaryState === "missing" ||
        row.summaryState === "locked" ||
        row.summaryState === "unavailable",
    );
  const hasLockedOrUnavailable = rows.some(
    (row) =>
      row.summaryState === "locked" || row.summaryState === "unavailable",
  );
  const hasSensitiveRows = rows.some(isRowSensitive);

  const expanded =
    userExpanded ?? (forceExpanded || hasRowIssues || loadState === "error");

  const loadErrorView = loadError ? describeHeaderError(loadError) : null;
  const maxReached = rows.length >= MAX_HEADER_RULES;

  return (
    <section
      className="fy-models-form-wide fy-headers-section"
      data-testid="custom-headers-section"
      data-invalid={hasRowIssues ? "true" : undefined}
      aria-labelledby={`${sectionId}-heading`}
    >
      <div className="fy-headers-header">
        <button
          type="button"
          className="fy-headers-toggle"
          aria-expanded={expanded}
          aria-controls={`${sectionId}-body`}
          onClick={() => setUserExpanded(!expanded)}
        >
          <span id={`${sectionId}-heading`} className="fy-headers-title">
            高级选项 · 自定义请求头
          </span>
          <span className="fy-headers-meta">
            {app !== "codex" ? (
              <Badge tone="neutral">仅 Codex</Badge>
            ) : loadState === "native_only" ? (
              <Badge tone="neutral">仅桌面端可用</Badge>
            ) : (
              <>
                <Badge tone={hasRowIssues ? "warning" : "neutral"}>
                  {rows.length} 项
                </Badge>
                {originState.pendingRowIds.length > 0 ? (
                  <Badge tone="warning">待重新授权</Badge>
                ) : null}
              </>
            )}
            <span className="fy-headers-toggle-label">
              {expanded ? "收起" : "展开"}
            </span>
          </span>
        </button>
      </div>

      {expanded ? (
        <div id={`${sectionId}-body`} className="fy-headers-body">
          {app !== "codex" ? (
            <InlineNotice tone="info">
              自定义 HTTP 请求头目前仅支持 Codex。{APP_DISPLAY_NAMES[app]}{" "}
              暂不支持原生自定义请求头，FyAgent
              不会静默忽略，也不会通过本地代理代填。
            </InlineNotice>
          ) : loadState === "native_only" ? (
            <InlineNotice tone="info">
              自定义请求头仅在 FyAgent
              桌面应用中可用，当前浏览器环境无法读取、试调或保存。
            </InlineNotice>
          ) : (
            <>
              <p className="fy-models-muted">
                用于企业网关、Cloudflare Access
                或私有代理鉴权。敏感值默认掩码并在保存后转为凭据引用；外部手写请求头会自动保留。
              </p>

              {loadState === "loading" ? (
                <div className="fy-headers-loading">
                  <Spinner label="正在读取自定义请求头" />
                  <span>正在读取已保存的自定义请求头…</span>
                </div>
              ) : null}

              {loadState === "error" && loadErrorView ? (
                <InlineNotice tone="error">
                  <div className="fy-models-save-feedback-body">
                    <strong>{loadErrorView.title}</strong>
                    <p>{loadErrorView.description}</p>
                    <div className="fy-models-actions">
                      <Button
                        disabled={disabled || retryingCredentials}
                        onClick={() => {
                          setUserExpanded(true);
                          onReload();
                        }}
                      >
                        重新读取
                      </Button>
                      {loadErrorView.action === "retry_credentials" ? (
                        <Button
                          className="fy-control-button-primary"
                          disabled={disabled || retryingCredentials}
                          onClick={() => {
                            setUserExpanded(true);
                            onRetryCredentials();
                          }}
                        >
                          {retryingCredentials ? "重试中…" : "重试凭据读取"}
                        </Button>
                      ) : null}
                    </div>
                  </div>
                </InlineNotice>
              ) : null}

              {originState.originChanged &&
              originState.requiredRowIds.length > 0 ? (
                <InlineNotice
                  tone={originState.isHttpsDowngrade ? "error" : "warning"}
                >
                  <div className="fy-models-save-feedback-body">
                    <strong>
                      {originState.isHttpsDowngrade
                        ? "服务地址已从 HTTPS 降级为 HTTP，敏感请求头已暂停发送"
                        : "服务地址已变更，敏感请求头已暂停发送"}
                    </strong>
                    <p>
                      已保存地址：<code>{originState.savedOrigin}</code> →
                      当前地址：
                      <code>{originState.currentOrigin ?? "未填写"}</code>。
                      {originState.isHttpsDowngrade
                        ? "降级至 HTTP 存在明文传输风险，服务端将阻断不安全的降级转发；如需继续请改回 HTTPS 或移除敏感请求头。"
                        : "请在下方逐项勾选授权发送给新地址，或先删除不再需要的敏感请求头。"}
                    </p>
                  </div>
                </InlineNotice>
              ) : null}

              {summaryError ? (
                <InlineNotice tone="error">{summaryError}</InlineNotice>
              ) : null}

              {rows.length === 0 && loadState !== "loading" ? (
                <div className="fy-headers-empty">
                  <p className="fy-models-muted">
                    尚未配置自定义请求头。需要向网关携带额外标识或鉴权头时可在此添加。
                  </p>
                </div>
              ) : null}

              {rows.length > 0 ? (
                <ul className="fy-headers-list" aria-label="自定义请求头列表">
                  {rows.map((row) => {
                    const rowError = rowErrors[row.id];
                    const nameSensitive = isSensitiveHeaderName(row.name);
                    const effectiveSensitive = isRowSensitive(row);
                    const needsOriginAuth = originState.requiredRowIds.includes(
                      row.id,
                    );
                    const originAuthorized = Boolean(
                      originState.currentOrigin &&
                        authorizedByRowId[row.id] === originState.currentOrigin,
                    );
                    const canRestoreCred = canRestoreBoundCredential(row);
                    const literalBytes =
                      row.sourceKind === "literal"
                        ? utf8ByteLength(row.value)
                        : 0;
                    const nameInputId = `${sectionId}-${row.id}-name`;
                    const sourceSelectId = `${sectionId}-${row.id}-source`;
                    const valueInputId = `${sectionId}-${row.id}-value`;

                    return (
                      <li
                        key={row.id}
                        className="fy-headers-row"
                        data-testid={`header-row-${row.id}`}
                        data-invalid={rowError ? "true" : undefined}
                      >
                        <div className="fy-headers-row-grid">
                          <div className="fy-control-field">
                            <label htmlFor={nameInputId}>请求头名称</label>
                            <Input
                              id={nameInputId}
                              data-header-row-id={row.id}
                              data-header-field="name"
                              disabled={disabled}
                              value={row.name}
                              placeholder="例如 X-Team-Id 或 CF-Access-Client-Secret"
                              autoComplete="off"
                              spellCheck={false}
                              aria-invalid={Boolean(rowError?.name)}
                              aria-describedby={
                                rowError?.name
                                  ? `${nameInputId}-error`
                                  : undefined
                              }
                              onChange={(event) =>
                                onUpdateRow(
                                  updateHeaderRowName(row, event.target.value),
                                )
                              }
                            />
                            {rowError?.name ? (
                              <span
                                id={`${nameInputId}-error`}
                                className="fy-control-field-error"
                                role="alert"
                              >
                                {rowError.name}
                              </span>
                            ) : null}
                          </div>

                          <div className="fy-control-field">
                            <label htmlFor={sourceSelectId}>来源</label>
                            <select
                              id={sourceSelectId}
                              className="fy-control-select"
                              disabled={disabled}
                              value={row.sourceKind}
                              onChange={(event) => {
                                const next = event.target.value;
                                if (
                                  next === "literal" ||
                                  next === "credential" ||
                                  next === "env"
                                ) {
                                  onUpdateRow(switchHeaderRowSource(row, next));
                                }
                              }}
                            >
                              {row.sourceKind === "credential" ||
                              canRestoreCred ? (
                                <option value="credential">已存凭据</option>
                              ) : null}
                              <option value="literal">直接填写</option>
                              <option value="env">环境变量</option>
                            </select>
                          </div>

                          <div className="fy-control-field fy-headers-value-field">
                            <label htmlFor={valueInputId}>
                              {row.sourceKind === "env"
                                ? "环境变量名"
                                : row.sourceKind === "credential"
                                  ? "凭据状态"
                                  : "请求头值"}
                            </label>
                            {row.sourceKind === "credential" ? (
                              <div className="fy-headers-credential-box">
                                <span className="fy-headers-credential-mask">
                                  ••••••••（
                                  {row.summaryState
                                    ? headerSummaryStateLabel(row.summaryState)
                                    : "已关联"}
                                  ）
                                </span>
                                <Button
                                  disabled={disabled}
                                  onClick={() =>
                                    onUpdateRow(
                                      switchHeaderRowSource(row, "literal"),
                                    )
                                  }
                                >
                                  更换值
                                </Button>
                              </div>
                            ) : row.sourceKind === "env" ? (
                              <Input
                                id={valueInputId}
                                data-header-row-id={row.id}
                                data-header-field="value"
                                disabled={disabled}
                                value={row.variable}
                                placeholder="例如 GATEWAY_TOKEN"
                                autoComplete="off"
                                spellCheck={false}
                                aria-invalid={Boolean(rowError?.value)}
                                aria-describedby={
                                  rowError?.value
                                    ? `${valueInputId}-error`
                                    : undefined
                                }
                                onChange={(event) =>
                                  onUpdateRow({
                                    ...row,
                                    variable: event.target.value,
                                  })
                                }
                              />
                            ) : effectiveSensitive ? (
                              <SecretInput
                                id={valueInputId}
                                data-header-row-id={row.id}
                                data-header-field="value"
                                disabled={disabled}
                                value={row.value}
                                placeholder="输入敏感请求头值"
                                autoComplete="off"
                                spellCheck={false}
                                revealLabel={`显示 ${row.name.trim() || "请求头"} 值`}
                                hideLabel={`隐藏 ${row.name.trim() || "请求头"} 值`}
                                aria-invalid={Boolean(rowError?.value)}
                                aria-describedby={
                                  rowError?.value
                                    ? `${valueInputId}-error`
                                    : undefined
                                }
                                onChange={(event) =>
                                  onUpdateRow({
                                    ...row,
                                    value: event.target.value,
                                  })
                                }
                              />
                            ) : (
                              <Input
                                id={valueInputId}
                                data-header-row-id={row.id}
                                data-header-field="value"
                                disabled={disabled}
                                value={row.value}
                                placeholder="输入公开请求头值"
                                autoComplete="off"
                                spellCheck={false}
                                aria-invalid={Boolean(rowError?.value)}
                                aria-describedby={
                                  rowError?.value
                                    ? `${valueInputId}-error`
                                    : undefined
                                }
                                onChange={(event) =>
                                  onUpdateRow({
                                    ...row,
                                    value: event.target.value,
                                  })
                                }
                              />
                            )}
                            {row.sourceKind === "literal" &&
                            literalBytes > MAX_HEADER_VALUE_BYTES - 200 ? (
                              <span className="fy-models-muted">
                                当前字节数：{literalBytes} /{" "}
                                {MAX_HEADER_VALUE_BYTES}
                              </span>
                            ) : null}
                            {rowError?.value ? (
                              <span
                                id={`${valueInputId}-error`}
                                className="fy-control-field-error"
                                role="alert"
                              >
                                {rowError.value}
                              </span>
                            ) : null}
                          </div>

                          <div className="fy-headers-row-actions">
                            <Button
                              disabled={disabled}
                              aria-label={`删除请求头 ${row.name.trim() || "未命名项"}`}
                              onClick={() => onRemoveRow(row.id)}
                            >
                              删除
                            </Button>
                          </div>
                        </div>

                        <div className="fy-headers-row-footer">
                          {row.sourceKind === "literal" ? (
                            <label className="fy-models-checkbox-row fy-models-checkbox-row-inline">
                              <Checkbox
                                disabled={
                                  disabled ||
                                  nameSensitive ||
                                  row.summarySensitive
                                }
                                checked={effectiveSensitive}
                                label={`将 ${row.name.trim() || "此请求头"} 标记为敏感`}
                                onCheckedChange={(checked) =>
                                  onUpdateRow({
                                    ...row,
                                    userMarkedSensitive: checked,
                                  })
                                }
                              />
                              <span>
                                {nameSensitive || row.summarySensitive
                                  ? "已自动启用敏感保护（保存后转为凭据引用）"
                                  : "标记为敏感（保存后转为凭据引用）"}
                              </span>
                            </label>
                          ) : null}

                          {row.sourceKind === "literal" && canRestoreCred ? (
                            <Button
                              disabled={disabled}
                              onClick={() =>
                                onUpdateRow(
                                  switchHeaderRowSource(row, "credential"),
                                )
                              }
                            >
                              保留原凭据
                            </Button>
                          ) : null}

                          {row.sourceKind === "env" ? (
                            <span className="fy-models-muted">
                              运行时从本机环境变量读取，不保存明文值。
                            </span>
                          ) : null}
                        </div>

                        {needsOriginAuth && originState.currentOrigin ? (
                          <div className="fy-headers-origin-auth">
                            <label className="fy-models-checkbox-row fy-models-checkbox-row-inline">
                              <Checkbox
                                disabled={disabled}
                                checked={originAuthorized}
                                label={`授权将 ${row.name.trim() || "此敏感请求头"} 发送给新地址 ${originState.currentOrigin}`}
                                onCheckedChange={(checked) =>
                                  onToggleOriginAuth(
                                    row.id,
                                    originState.currentOrigin!,
                                    checked,
                                  )
                                }
                              />
                              <span>
                                授权发送给新地址{" "}
                                <code>{originState.currentOrigin}</code>
                              </span>
                            </label>
                          </div>
                        ) : null}

                        {rowError?.general ? (
                          <span className="fy-control-field-error" role="alert">
                            {rowError.general}
                          </span>
                        ) : null}
                      </li>
                    );
                  })}
                </ul>
              ) : null}

              {hasSensitiveRows ? (
                <div className="fy-headers-store-row">
                  <div className="fy-control-field">
                    <label htmlFor={`${sectionId}-credential-store`}>
                      敏感请求头存储位置
                    </label>
                    <select
                      id={`${sectionId}-credential-store`}
                      className="fy-control-select"
                      disabled={disabled}
                      value={credentialStore}
                      onChange={(event) => {
                        const value = event.target.value;
                        if (value === "native" || value === "localVault") {
                          onCredentialStoreChange(value);
                        }
                      }}
                    >
                      <option value="native">系统凭据库（默认）</option>
                      <option value="localVault">本地加密口令仓</option>
                    </select>
                  </div>
                  <p className="fy-models-muted">
                    默认使用系统凭据库；仅在明确选择时使用本地加密口令仓。
                  </p>
                </div>
              ) : null}

              <div className="fy-headers-toolbar">
                <Button
                  disabled={disabled || maxReached}
                  title={
                    maxReached
                      ? `最多支持 ${String(MAX_HEADER_RULES)} 条自定义请求头`
                      : undefined
                  }
                  onClick={() => {
                    setUserExpanded(true);
                    onAddRow();
                  }}
                >
                  添加请求头
                </Button>
                {hasLockedOrUnavailable ? (
                  <Button
                    disabled={disabled || retryingCredentials}
                    onClick={() => {
                      setUserExpanded(true);
                      onRetryCredentials();
                    }}
                  >
                    {retryingCredentials ? "重试中…" : "重试凭据读取"}
                  </Button>
                ) : null}
                {draftTrialSlot}
                {maxReached ? (
                  <span className="fy-models-muted">
                    已达 {MAX_HEADER_RULES} 条上限。
                  </span>
                ) : null}
              </div>
            </>
          )}
        </div>
      ) : null}
    </section>
  );
}
