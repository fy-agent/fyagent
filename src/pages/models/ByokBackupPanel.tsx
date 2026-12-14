import { CaretDownIcon } from "@phosphor-icons/react/dist/csr/CaretDown";
import {
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  type FormEvent,
  type ReactNode,
} from "react";

import {
  ATTEMPT_OUTCOME_META,
  BILLING_KIND_LABELS,
  BILLING_KIND_OPTIONS,
  BYOK_BACKUP_ERRORS,
  MAX_EXPIRY_WINDOW_MS,
  computeDraftConsentKey,
  createEmptyByokBackupDraft,
  formatDisplayTimestamp,
  formatLocalDateTimeInput,
  formatUsdMicros,
  formatUsdMicrosDifference,
  parseBackupOverview,
  policiesEqual,
  validateByokBackupDraft,
  type BackupOverview,
  type BackupParty,
  type BackupPolicy,
  type BackupSource,
  type BillingDraft,
  type ByokBackupDraft,
  type ByokBackupFieldKey,
  type ByokBackupPort,
} from "../../shared/features/byok-backup";
import { Button } from "../../shared/ui/Button";
import {
  Badge,
  Checkbox,
  InlineNotice,
  Input,
  Spinner,
} from "../../shared/ui/primitives";

import "./ByokBackupPanel.css";

export interface ByokBackupPanelProps {
  port: ByokBackupPort;
}

type LoadState = "idle" | "loading" | "ready" | "error";
type BusyMode = "idle" | "loading" | "checking" | "saving" | "revoking";

interface ActionNotice {
  readonly tone: "info" | "warning" | "error";
  readonly text: string;
}

const EXPIRY_PRESETS: ReadonlyArray<{
  readonly label: string;
  readonly offsetMs: number;
}> = [
  { label: "1 小时后", offsetMs: 60 * 60 * 1000 },
  { label: "24 小时后", offsetMs: 24 * 60 * 60 * 1000 },
  { label: "7 天后", offsetMs: 7 * 24 * 60 * 60 * 1000 },
  // Stay 10 minutes inside the 30-day ceiling so minute rounding never exceeds 30 days.
  { label: "30 天内", offsetMs: MAX_EXPIRY_WINDOW_MS - 10 * 60 * 1000 },
];

function formatPartySourceSummary(
  party: BackupParty,
  sourceMap: ReadonlyMap<string, BackupSource>,
): { title: string; detail: string } {
  const source = sourceMap.get(party.id);
  if (!source) {
    return {
      title: "原来源已不存在",
      detail: "该来源已从已核实列表中移除，但现有授权仍可独立撤销。",
    };
  }
  const changed = source.revision !== party.revision;
  return {
    title: source.name || "未命名来源",
    detail: `${source.model || "未指定模型"} · ${source.origin || "未提供地址"}${changed ? "（来源配置已变更）" : ""}`,
  };
}

function formatBillingSummary(party: BackupParty): string {
  const { billing } = party;
  return [
    BILLING_KIND_LABELS[billing.kind],
    `组织 ${billing.orgId}`,
    `主体 ${billing.billingEntity}`,
    `地区 ${billing.region}`,
    `合规域 ${billing.complianceDomain}`,
  ].join(" · ");
}

function resolveAttemptSourceName(
  sourceId: string,
  sourceMap: ReadonlyMap<string, BackupSource>,
): string {
  const source = sourceMap.get(sourceId);
  if (!source) return "已移除的来源";
  return source.name || "未命名来源";
}

function FieldSlot({
  id,
  label,
  hint,
  hintId,
  error,
  errorId,
  children,
}: {
  id: string;
  label: string;
  hint?: string;
  hintId?: string;
  error?: string;
  errorId?: string;
  children: ReactNode;
}) {
  return (
    <div className="fy-control-field">
      <label htmlFor={id}>{label}</label>
      {children}
      {hint ? (
        <span id={hintId} className="fy-byok-backup-hint">
          {hint}
        </span>
      ) : null}
      {error ? (
        <span id={errorId} className="fy-control-field-error">
          {error}
        </span>
      ) : null}
    </div>
  );
}

export function ByokBackupPanel({ port }: ByokBackupPanelProps) {
  const panelId = useId();
  const headingId = `${panelId}-heading`;
  const bodyId = `${panelId}-body`;
  const consentId = `${panelId}-consent`;
  const attemptsHeadingId = `${panelId}-attempts-heading`;

  const [expanded, setExpanded] = useState(false);
  const [loadState, setLoadState] = useState<LoadState>("idle");
  const [busyMode, setBusyMode] = useState<BusyMode>("idle");
  const [overview, setOverview] = useState<BackupOverview | null>(null);
  const [needsVersionCheck, setNeedsVersionCheck] = useState(false);
  const [actionNotice, setActionNotice] = useState<ActionNotice | null>(null);
  const [draft, setDraft] = useState<ByokBackupDraft>(
    createEmptyByokBackupDraft,
  );
  const [touched, setTouched] = useState<
    Partial<Record<ByokBackupFieldKey, boolean>>
  >({});
  const [showAllErrors, setShowAllErrors] = useState(false);
  const [consentedDraftKey, setConsentedDraftKey] = useState<string | null>(
    null,
  );
  const [nowMs, setNowMs] = useState(() => Date.now());

  const inFlightRef = useRef(false);
  const mountedRef = useRef(true);
  const portRef = useRef(port);

  useEffect(() => {
    portRef.current = port;
  }, [port]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const runRead = useCallback(
    async (mode: "loading" | "checking", hasExistingOverview: boolean) => {
      if (inFlightRef.current) return;
      inFlightRef.current = true;
      setBusyMode(mode);
      setNowMs(Date.now());
      if (!hasExistingOverview) {
        setLoadState("loading");
      }

      try {
        const raw = await portRef.current.read();
        if (!mountedRef.current) return;
        const parsed = parseBackupOverview(raw);
        setNowMs(Date.now());
        if (!parsed) {
          if (!hasExistingOverview) {
            setLoadState("error");
          } else {
            setNeedsVersionCheck(true);
          }
          setActionNotice({
            tone: "error",
            text: BYOK_BACKUP_ERRORS.invalidOverview,
          });
          return;
        }
        setOverview(parsed);
        setLoadState("ready");
        setNeedsVersionCheck(false);
        if (parsed.policy !== null) {
          setConsentedDraftKey(null);
        }
        setActionNotice((current) => {
          if (mode === "checking" && current?.tone === "error") {
            return {
              tone: "info",
              text: "已重新检查当前状态与版本，请核对下方配置。",
            };
          }
          return mode === "checking" ? null : current;
        });
      } catch {
        if (!mountedRef.current) return;
        if (!hasExistingOverview) {
          setLoadState("error");
        } else {
          setNeedsVersionCheck(true);
        }
        setActionNotice({
          tone: "error",
          text: BYOK_BACKUP_ERRORS.readFailed,
        });
      } finally {
        if (mountedRef.current) {
          inFlightRef.current = false;
          setBusyMode("idle");
        }
      }
    },
    [],
  );

  const runMutation = useCallback(
    async (kind: "save" | "revoke", nextPolicy: BackupPolicy | null) => {
      if (inFlightRef.current || !overview || needsVersionCheck) return;
      inFlightRef.current = true;
      const previousVersion = overview.version;
      setBusyMode(kind === "save" ? "saving" : "revoking");
      setActionNotice(null);

      let updateSucceeded: boolean;
      try {
        const updatedRaw = await portRef.current.update({
          expectedVersion: previousVersion,
          policy: nextPolicy,
        });
        updateSucceeded = parseBackupOverview(updatedRaw) !== null;
      } catch {
        updateSucceeded = false;
      }

      if (!mountedRef.current) return;

      let readBack: BackupOverview | null;
      try {
        const readRaw = await portRef.current.read();
        readBack = parseBackupOverview(readRaw);
      } catch {
        readBack = null;
      }

      if (!mountedRef.current) return;
      setNowMs(Date.now());

      if (!readBack) {
        setNeedsVersionCheck(true);
        setActionNotice({
          tone: "error",
          text: updateSucceeded
            ? kind === "save"
              ? BYOK_BACKUP_ERRORS.saveUnconfirmedReadFailed
              : BYOK_BACKUP_ERRORS.revokeUnconfirmedReadFailed
            : BYOK_BACKUP_ERRORS.updateFailedReadFailed,
        });
        inFlightRef.current = false;
        setBusyMode("idle");
        return;
      }

      setOverview(readBack);
      setLoadState("ready");
      setNeedsVersionCheck(false);
      setConsentedDraftKey(null);

      if (updateSucceeded) {
        const versionAdvanced =
          readBack.version !== null && readBack.version !== previousVersion;
        const confirmed =
          kind === "save"
            ? versionAdvanced && policiesEqual(readBack.policy, nextPolicy)
            : versionAdvanced && readBack.policy === null;

        if (confirmed) {
          setDraft(createEmptyByokBackupDraft());
          setTouched({});
          setShowAllErrors(false);
          setActionNotice({
            tone: "info",
            text:
              kind === "save"
                ? "已启用备用 API Key 容灾授权。"
                : "已撤销备用 API Key 容灾授权。近期脱敏切换记录已保留。",
          });
        } else {
          setActionNotice({
            tone: "warning",
            text:
              kind === "save"
                ? BYOK_BACKUP_ERRORS.saveMismatch
                : BYOK_BACKUP_ERRORS.revokeMismatch,
          });
        }
      } else if (readBack.version !== previousVersion) {
        setActionNotice({
          tone: "warning",
          text: BYOK_BACKUP_ERRORS.updateFailedVersionChanged,
        });
      } else {
        setActionNotice({
          tone: "error",
          text: BYOK_BACKUP_ERRORS.updateFailedUnchanged,
        });
      }

      inFlightRef.current = false;
      setBusyMode("idle");
    },
    [needsVersionCheck, overview],
  );

  const handleToggle = () => {
    const nextExpanded = !expanded;
    setExpanded(nextExpanded);
    if (nextExpanded) {
      setNowMs(Date.now());
    }
    if (
      nextExpanded &&
      (loadState === "idle" || (loadState === "error" && overview === null))
    ) {
      void runRead("loading", false);
    }
  };

  const sourceMap = new Map<string, BackupSource>();
  if (overview) {
    for (const source of overview.sources) {
      sourceMap.set(source.id, source);
    }
  }

  const busy = busyMode !== "idle";
  const controlsLocked = busy || needsVersionCheck;
  const currentDraftKey = overview
    ? computeDraftConsentKey(overview, draft)
    : null;
  const consentChecked =
    currentDraftKey !== null && consentedDraftKey === currentDraftKey;

  const validation = overview
    ? validateByokBackupDraft(overview, draft, consentChecked, nowMs)
    : null;

  const primarySource = validation?.primarySource ?? null;
  const otherSources =
    overview && primarySource
      ? overview.sources.filter((source) => source.id !== primarySource.id)
      : [];
  const sameModelBackupCount = primarySource
    ? otherSources.filter((source) => source.model === primarySource.model)
        .length
    : 0;

  const updatePrimaryBilling = (patch: Partial<BillingDraft>) => {
    setDraft((current) => ({
      ...current,
      primaryBilling: { ...current.primaryBilling, ...patch },
    }));
  };

  const updateBackupBilling = (patch: Partial<BillingDraft>) => {
    setDraft((current) => ({
      ...current,
      backupBilling: { ...current.backupBilling, ...patch },
    }));
  };

  const markTouched = (field: ByokBackupFieldKey) => {
    setTouched((current) =>
      current[field] ? current : { ...current, [field]: true },
    );
  };

  const visibleFieldError = (
    field: ByokBackupFieldKey,
    rawValue: string,
  ): string | undefined => {
    const error = validation?.fieldErrors[field];
    if (!error) return undefined;
    if (showAllErrors || touched[field] || rawValue.length > 0) {
      return error;
    }
    return undefined;
  };

  const handleSaveSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (inFlightRef.current || !overview || needsVersionCheck) return;
    const liveNowMs = Date.now();
    setNowMs(liveNowMs);
    const liveValidation = validateByokBackupDraft(
      overview,
      draft,
      consentChecked,
      liveNowMs,
    );
    if (!liveValidation.ok || !liveValidation.policy) {
      setShowAllErrors(true);
      return;
    }
    void runMutation("save", liveValidation.policy);
  };

  const handleRevoke = () => {
    if (inFlightRef.current || !overview || needsVersionCheck) return;
    if (overview.policy === null) return;
    void runMutation("revoke", null);
  };

  const headerStatus = (() => {
    if (loadState === "idle") {
      return { label: "默认关闭", tone: "neutral" as const };
    }
    if (loadState === "loading" && !overview) {
      return { label: "读取中", tone: "neutral" as const };
    }
    if (loadState === "error" && !overview) {
      return { label: "读取失败", tone: "danger" as const };
    }
    if (needsVersionCheck) {
      return { label: "状态待核查", tone: "danger" as const };
    }
    if (overview?.policy) {
      return overview.eligible
        ? { label: "已授权 · 生效中", tone: "ok" as const }
        : { label: "已授权 · 当前未生效", tone: "warning" as const };
    }
    return { label: "未启用", tone: "neutral" as const };
  })();

  const activePolicy = overview?.policy ?? null;
  const activePrimarySummary = activePolicy
    ? formatPartySourceSummary(activePolicy.primary, sourceMap)
    : null;
  const activeBackupSummary = activePolicy
    ? formatPartySourceSummary(activePolicy.backup, sourceMap)
    : null;
  const remainingMicros = activePolicy
    ? Math.max(0, activePolicy.capUsdMicros - (overview?.usedUsdMicros ?? 0))
    : 0;
  const policyExpired = Boolean(
    activePolicy && activePolicy.expiresAtMs <= nowMs,
  );
  const budgetExhausted = Boolean(
    activePolicy && (overview?.usedUsdMicros ?? 0) >= activePolicy.capUsdMicros,
  );
  const saveDisabled = Boolean(
    controlsLocked || !validation?.ok || !validation.policy,
  );

  const primaryKindErr = visibleFieldError(
    "primaryKind",
    draft.primaryBilling.kind,
  );
  const primaryOrgErr = visibleFieldError(
    "primaryOrgId",
    draft.primaryBilling.orgId,
  );
  const primaryEntityErr = visibleFieldError(
    "primaryBillingEntity",
    draft.primaryBilling.billingEntity,
  );
  const primaryRegionErr = visibleFieldError(
    "primaryRegion",
    draft.primaryBilling.region,
  );
  const primaryDomainErr = visibleFieldError(
    "primaryComplianceDomain",
    draft.primaryBilling.complianceDomain,
  );
  const primaryUsdErr = visibleFieldError(
    "primaryFixedUsd",
    draft.primaryFixedUsd,
  );

  const backupIdErr = visibleFieldError("backupId", draft.backupId);
  const backupKindErr = visibleFieldError(
    "backupKind",
    draft.backupBilling.kind,
  );
  const backupOrgErr = visibleFieldError(
    "backupOrgId",
    draft.backupBilling.orgId,
  );
  const backupEntityErr = visibleFieldError(
    "backupBillingEntity",
    draft.backupBilling.billingEntity,
  );
  const backupRegionErr = visibleFieldError(
    "backupRegion",
    draft.backupBilling.region,
  );
  const backupDomainErr = visibleFieldError(
    "backupComplianceDomain",
    draft.backupBilling.complianceDomain,
  );
  const backupUsdErr = visibleFieldError(
    "backupFixedUsd",
    draft.backupFixedUsd,
  );
  const capUsdErr = visibleFieldError("capUsd", draft.capUsd);
  const expiresErr = visibleFieldError("expiresAtInput", draft.expiresAtInput);

  return (
    <section
      className="fy-byok-backup-panel fy-models-form-wide"
      data-testid="byok-backup-panel"
      aria-labelledby={headingId}
    >
      <div className="fy-byok-backup-header">
        <button
          type="button"
          className="fy-byok-backup-toggle"
          aria-expanded={expanded}
          aria-controls={bodyId}
          onClick={handleToggle}
        >
          <span id={headingId} className="fy-byok-backup-title">
            备用 API Key 容灾（仅 Codex 代理纯文本）
          </span>
          <span className="fy-byok-backup-meta">
            <Badge tone={headerStatus.tone}>{headerStatus.label}</Badge>
            <span className="fy-byok-backup-toggle-label">
              {expanded ? "收起" : "展开"}
            </span>
            <span
              className="fy-byok-backup-caret"
              data-open={expanded ? "true" : "false"}
              aria-hidden
            >
              <CaretDownIcon size={14} weight="bold" />
            </span>
          </span>
        </button>
      </div>

      {expanded ? (
        <div id={bodyId} className="fy-byok-backup-body">
          {loadState === "loading" && !overview ? (
            <div className="fy-byok-backup-loading">
              <Spinner label="正在读取备用容灾状态" />
              <span>正在读取备用容灾状态…</span>
            </div>
          ) : null}

          {loadState === "error" && !overview ? (
            <InlineNotice tone="error">
              <div className="fy-byok-backup-notice-body">
                <p>{actionNotice?.text ?? BYOK_BACKUP_ERRORS.readFailed}</p>
                <div className="fy-byok-backup-actions">
                  <Button
                    disabled={busy}
                    onClick={() => void runRead("loading", false)}
                  >
                    重新读取
                  </Button>
                </div>
              </div>
            </InlineNotice>
          ) : null}

          {overview ? (
            <>
              <div className="fy-byok-backup-toolbar">
                <p className="fy-byok-backup-toolbar-copy">
                  默认关闭，仅在显式预授权后生效；支持随时独立撤销。
                  {overview.version ? ` 当前状态版本：${overview.version}` : ""}
                </p>
                <Button
                  disabled={busy}
                  onClick={() => void runRead("checking", true)}
                >
                  {busyMode === "checking"
                    ? "检查中…"
                    : needsVersionCheck
                      ? "检查当前状态"
                      : "刷新状态"}
                </Button>
              </div>

              {actionNotice ? (
                <InlineNotice tone={actionNotice.tone}>
                  <div className="fy-byok-backup-notice-body">
                    <p>{actionNotice.text}</p>
                  </div>
                </InlineNotice>
              ) : null}

              {activePolicy ? (
                <div className="fy-byok-backup-form">
                  {!overview.eligible ? (
                    <InlineNotice tone="warning">
                      <div className="fy-byok-backup-notice-body">
                        <p>
                          现有授权当前未满足执行条件（可能因来源已移除或配置变更、当前未接管主来源、已指定上联网代理、有待核对的请求、授权额度已占满或已超过有效期），自动切换不会触发。
                        </p>
                      </div>
                    </InlineNotice>
                  ) : null}

                  <div
                    className="fy-byok-backup-summary-grid"
                    aria-label="当前已授权的备用容灾配置"
                  >
                    <div className="fy-byok-backup-summary-item">
                      <span>当前生效状态</span>
                      <strong>
                        {overview.eligible ? "满足条件 · 生效中" : "当前未生效"}
                      </strong>
                      {policyExpired ? (
                        <span className="fy-byok-backup-summary-sub">
                          已超过授权有效期
                        </span>
                      ) : null}
                      {budgetExhausted ? (
                        <span className="fy-byok-backup-summary-sub">
                          授权额度已占满
                        </span>
                      ) : null}
                    </div>

                    <div className="fy-byok-backup-summary-item">
                      <span>主来源</span>
                      <strong>{activePrimarySummary?.title}</strong>
                      <span className="fy-byok-backup-summary-sub">
                        {activePrimarySummary?.detail}
                      </span>
                      <span className="fy-byok-backup-summary-sub">
                        单次报价{" "}
                        {formatUsdMicros(activePolicy.primary.fixedUsdMicros)} ·{" "}
                        {formatBillingSummary(activePolicy.primary)}
                      </span>
                    </div>

                    <div className="fy-byok-backup-summary-item">
                      <span>备用来源</span>
                      <strong>{activeBackupSummary?.title}</strong>
                      <span className="fy-byok-backup-summary-sub">
                        {activeBackupSummary?.detail}
                      </span>
                      <span className="fy-byok-backup-summary-sub">
                        单次报价{" "}
                        {formatUsdMicros(activePolicy.backup.fixedUsdMicros)} ·{" "}
                        {formatBillingSummary(activePolicy.backup)}
                      </span>
                    </div>

                    <div className="fy-byok-backup-summary-item">
                      <span>费用差异</span>
                      <strong>
                        {formatUsdMicrosDifference(
                          activePolicy.primary.fixedUsdMicros,
                          activePolicy.backup.fixedUsdMicros,
                        )}
                      </strong>
                      <span className="fy-byok-backup-summary-sub">
                        每次尝试保守占满备用单次报价，失败不返还。
                      </span>
                    </div>

                    <div className="fy-byok-backup-summary-item">
                      <span>授权额度（非账单）</span>
                      <strong>
                        已预留 {formatUsdMicros(overview.usedUsdMicros)} / 上限{" "}
                        {formatUsdMicros(activePolicy.capUsdMicros)}
                      </strong>
                      <span className="fy-byok-backup-summary-sub">
                        剩余可用授权额度 {formatUsdMicros(remainingMicros)}
                        ；实际费用以服务商合同与账单为准。
                      </span>
                    </div>

                    <div className="fy-byok-backup-summary-item">
                      <span>适用范围与有效期</span>
                      <strong>
                        仅 Codex 代理纯文本、无工具和附件、非流式、每次最多 1
                        条备用
                      </strong>
                      <span className="fy-byok-backup-summary-sub">
                        有效期至{" "}
                        {formatDisplayTimestamp(activePolicy.expiresAtMs)}
                      </span>
                    </div>
                  </div>

                  <p className="fy-byok-backup-hint">
                    当前已有备用容灾授权，不能直接覆盖。如需更换来源、报价、额度或有效期，请先撤销现有授权后再重新设置；即使原来源已不存在，也可直接撤销。
                  </p>

                  <div className="fy-byok-backup-actions">
                    <Button
                      className="fy-control-button-danger"
                      disabled={controlsLocked}
                      onClick={handleRevoke}
                    >
                      {busyMode === "revoking" ? "撤销中…" : "撤销备用授权"}
                    </Button>
                  </div>
                </div>
              ) : (
                <>
                  <div className="fy-byok-backup-rules">
                    <h4 className="fy-byok-backup-rules-title">
                      固定安全边界与计费说明
                    </h4>
                    <ul className="fy-byok-backup-rules-list">
                      <li>
                        固定范围：仅 Codex
                        代理纯文本、无工具和附件、非流式、每次最多一条备用。
                      </li>
                      <li>
                        触发限制：仅当主端确定未发送（连接 / DNS / TLS
                        故障，或经核验未产生副作用的 502 / 503 / 504
                        网关不可用）时才切换。
                      </li>
                      <li>
                        硬性禁止：429 限流（零例外）、认证失败（401 /
                        403）、政策拒绝、请求已发送或结果未知，以及订阅账号轮换或跨主体切换一律禁止自动切换。
                      </li>
                      <li>
                        合同与额度：仅适用于用户依据合同明确确认的固定单次收费、同一付款人
                        / 组织 / 地区 / 合规域且相同模型的原生 API
                        来源。每次尝试按备用单次报价保守占满授权额度，即使失败也不返还；此处上限是授权额度，不是服务商账单。
                      </li>
                    </ul>
                  </div>

                  {validation?.blockerError ? (
                    <InlineNotice tone="warning">
                      <div className="fy-byok-backup-notice-body">
                        <p>{validation.blockerError}</p>
                      </div>
                    </InlineNotice>
                  ) : primarySource ? (
                    <form
                      className="fy-byok-backup-form"
                      onSubmit={handleSaveSubmit}
                      noValidate
                    >
                      <div className="fy-byok-backup-card">
                        <div className="fy-byok-backup-card-head">
                          <h4 className="fy-byok-backup-subheading">
                            主来源（当前本机接管）
                          </h4>
                          <Badge tone="accent">{primarySource.model}</Badge>
                        </div>
                        <p className="fy-byok-backup-source-meta">
                          <span>
                            名称：{primarySource.name || "未命名来源"}
                          </span>
                          <span>地址：{primarySource.origin || "未提供"}</span>
                        </p>
                        <p className="fy-byok-backup-hint">
                          请依据主来源的服务商合同逐项填写付款资料与固定单次报价，系统不会根据名称推断，也不在此收集密钥或凭据。
                        </p>

                        <div className="fy-byok-backup-field-grid">
                          <FieldSlot
                            id={`${panelId}-primaryKind`}
                            label="主来源主体类型"
                            error={primaryKindErr}
                            errorId={`${panelId}-err-primaryKind`}
                          >
                            <select
                              id={`${panelId}-primaryKind`}
                              className="fy-control-select"
                              value={draft.primaryBilling.kind}
                              disabled={controlsLocked}
                              aria-invalid={
                                Boolean(primaryKindErr) || undefined
                              }
                              aria-describedby={
                                primaryKindErr
                                  ? `${panelId}-err-primaryKind`
                                  : undefined
                              }
                              onBlur={() => markTouched("primaryKind")}
                              onChange={(event) => {
                                const value = event.currentTarget
                                  .value as BillingDraft["kind"];
                                updatePrimaryBilling({ kind: value });
                              }}
                            >
                              <option value="">请选择主体类型</option>
                              {BILLING_KIND_OPTIONS.map((option) => (
                                <option key={option.value} value={option.value}>
                                  {option.label}
                                </option>
                              ))}
                            </select>
                          </FieldSlot>

                          <FieldSlot
                            id={`${panelId}-primaryOrgId`}
                            label="主来源组织标识"
                            error={primaryOrgErr}
                            errorId={`${panelId}-err-primaryOrgId`}
                          >
                            <Input
                              id={`${panelId}-primaryOrgId`}
                              type="text"
                              autoComplete="off"
                              value={draft.primaryBilling.orgId}
                              disabled={controlsLocked}
                              aria-invalid={Boolean(primaryOrgErr) || undefined}
                              aria-describedby={
                                primaryOrgErr
                                  ? `${panelId}-err-primaryOrgId`
                                  : undefined
                              }
                              onBlur={() => markTouched("primaryOrgId")}
                              onChange={(event) => {
                                const value = event.currentTarget.value;
                                updatePrimaryBilling({ orgId: value });
                              }}
                            />
                          </FieldSlot>

                          <FieldSlot
                            id={`${panelId}-primaryBillingEntity`}
                            label="主来源付款主体"
                            error={primaryEntityErr}
                            errorId={`${panelId}-err-primaryBillingEntity`}
                          >
                            <Input
                              id={`${panelId}-primaryBillingEntity`}
                              type="text"
                              autoComplete="off"
                              value={draft.primaryBilling.billingEntity}
                              disabled={controlsLocked}
                              aria-invalid={
                                Boolean(primaryEntityErr) || undefined
                              }
                              aria-describedby={
                                primaryEntityErr
                                  ? `${panelId}-err-primaryBillingEntity`
                                  : undefined
                              }
                              onBlur={() => markTouched("primaryBillingEntity")}
                              onChange={(event) => {
                                const value = event.currentTarget.value;
                                updatePrimaryBilling({ billingEntity: value });
                              }}
                            />
                          </FieldSlot>

                          <FieldSlot
                            id={`${panelId}-primaryRegion`}
                            label="主来源地区"
                            error={primaryRegionErr}
                            errorId={`${panelId}-err-primaryRegion`}
                          >
                            <Input
                              id={`${panelId}-primaryRegion`}
                              type="text"
                              autoComplete="off"
                              value={draft.primaryBilling.region}
                              disabled={controlsLocked}
                              aria-invalid={
                                Boolean(primaryRegionErr) || undefined
                              }
                              aria-describedby={
                                primaryRegionErr
                                  ? `${panelId}-err-primaryRegion`
                                  : undefined
                              }
                              onBlur={() => markTouched("primaryRegion")}
                              onChange={(event) => {
                                const value = event.currentTarget.value;
                                updatePrimaryBilling({ region: value });
                              }}
                            />
                          </FieldSlot>

                          <FieldSlot
                            id={`${panelId}-primaryComplianceDomain`}
                            label="主来源合规域"
                            error={primaryDomainErr}
                            errorId={`${panelId}-err-primaryComplianceDomain`}
                          >
                            <Input
                              id={`${panelId}-primaryComplianceDomain`}
                              type="text"
                              autoComplete="off"
                              value={draft.primaryBilling.complianceDomain}
                              disabled={controlsLocked}
                              aria-invalid={
                                Boolean(primaryDomainErr) || undefined
                              }
                              aria-describedby={
                                primaryDomainErr
                                  ? `${panelId}-err-primaryComplianceDomain`
                                  : undefined
                              }
                              onBlur={() =>
                                markTouched("primaryComplianceDomain")
                              }
                              onChange={(event) => {
                                const value = event.currentTarget.value;
                                updatePrimaryBilling({
                                  complianceDomain: value,
                                });
                              }}
                            />
                          </FieldSlot>

                          <FieldSlot
                            id={`${panelId}-primaryFixedUsd`}
                            label="主来源固定单次报价（美元）"
                            error={primaryUsdErr}
                            errorId={`${panelId}-err-primaryFixedUsd`}
                          >
                            <Input
                              id={`${panelId}-primaryFixedUsd`}
                              type="text"
                              inputMode="decimal"
                              autoComplete="off"
                              placeholder="例如 0.015"
                              value={draft.primaryFixedUsd}
                              disabled={controlsLocked}
                              aria-invalid={Boolean(primaryUsdErr) || undefined}
                              aria-describedby={
                                primaryUsdErr
                                  ? `${panelId}-err-primaryFixedUsd`
                                  : undefined
                              }
                              onBlur={() => markTouched("primaryFixedUsd")}
                              onChange={(event) => {
                                const value = event.currentTarget.value;
                                setDraft((current) => ({
                                  ...current,
                                  primaryFixedUsd: value,
                                }));
                              }}
                            />
                          </FieldSlot>
                        </div>
                      </div>

                      <div className="fy-byok-backup-card">
                        <div className="fy-byok-backup-card-head">
                          <h4 className="fy-byok-backup-subheading">
                            备用来源（须相同模型与同一计费主体）
                          </h4>
                          <Badge tone="neutral">
                            可选同模型 {sameModelBackupCount} 条
                          </Badge>
                        </div>

                        {otherSources.length === 0 ? (
                          <InlineNotice tone="warning">
                            <div className="fy-byok-backup-notice-body">
                              <p>
                                暂无其他已核实的原生自备 API
                                来源可选。请先新增并绑定另一条使用相同模型（
                                {primarySource.model}）的来源。
                              </p>
                            </div>
                          </InlineNotice>
                        ) : null}

                        <FieldSlot
                          id={`${panelId}-backupId`}
                          label="备用来源"
                          error={backupIdErr}
                          errorId={`${panelId}-err-backupId`}
                        >
                          <select
                            id={`${panelId}-backupId`}
                            className="fy-control-select"
                            value={draft.backupId}
                            disabled={
                              controlsLocked || otherSources.length === 0
                            }
                            aria-invalid={Boolean(backupIdErr) || undefined}
                            aria-describedby={
                              backupIdErr
                                ? `${panelId}-err-backupId`
                                : undefined
                            }
                            onBlur={() => markTouched("backupId")}
                            onChange={(event) => {
                              const value = event.currentTarget.value;
                              setDraft((current) => ({
                                ...current,
                                backupId: value,
                              }));
                            }}
                          >
                            <option value="">请选择备用来源</option>
                            {otherSources.map((source) => (
                              <option key={source.id} value={source.id}>
                                {source.name || "未命名来源"} ·{" "}
                                {source.model || "未指定模型"} ·{" "}
                                {source.origin || "未提供地址"}
                                {source.model !== primarySource.model
                                  ? "（模型不一致）"
                                  : ""}
                              </option>
                            ))}
                          </select>
                        </FieldSlot>

                        <p className="fy-byok-backup-hint">
                          请依据备用来源的服务商合同独立填写付款资料与固定单次报价，不根据名称推断。
                        </p>

                        <div className="fy-byok-backup-field-grid">
                          <FieldSlot
                            id={`${panelId}-backupKind`}
                            label="备用来源主体类型"
                            error={backupKindErr}
                            errorId={`${panelId}-err-backupKind`}
                          >
                            <select
                              id={`${panelId}-backupKind`}
                              className="fy-control-select"
                              value={draft.backupBilling.kind}
                              disabled={controlsLocked}
                              aria-invalid={Boolean(backupKindErr) || undefined}
                              aria-describedby={
                                backupKindErr
                                  ? `${panelId}-err-backupKind`
                                  : undefined
                              }
                              onBlur={() => markTouched("backupKind")}
                              onChange={(event) => {
                                const value = event.currentTarget
                                  .value as BillingDraft["kind"];
                                updateBackupBilling({ kind: value });
                              }}
                            >
                              <option value="">请选择主体类型</option>
                              {BILLING_KIND_OPTIONS.map((option) => (
                                <option key={option.value} value={option.value}>
                                  {option.label}
                                </option>
                              ))}
                            </select>
                          </FieldSlot>

                          <FieldSlot
                            id={`${panelId}-backupOrgId`}
                            label="备用来源组织标识"
                            error={backupOrgErr}
                            errorId={`${panelId}-err-backupOrgId`}
                          >
                            <Input
                              id={`${panelId}-backupOrgId`}
                              type="text"
                              autoComplete="off"
                              value={draft.backupBilling.orgId}
                              disabled={controlsLocked}
                              aria-invalid={Boolean(backupOrgErr) || undefined}
                              aria-describedby={
                                backupOrgErr
                                  ? `${panelId}-err-backupOrgId`
                                  : undefined
                              }
                              onBlur={() => markTouched("backupOrgId")}
                              onChange={(event) => {
                                const value = event.currentTarget.value;
                                updateBackupBilling({ orgId: value });
                              }}
                            />
                          </FieldSlot>

                          <FieldSlot
                            id={`${panelId}-backupBillingEntity`}
                            label="备用来源付款主体"
                            error={backupEntityErr}
                            errorId={`${panelId}-err-backupBillingEntity`}
                          >
                            <Input
                              id={`${panelId}-backupBillingEntity`}
                              type="text"
                              autoComplete="off"
                              value={draft.backupBilling.billingEntity}
                              disabled={controlsLocked}
                              aria-invalid={
                                Boolean(backupEntityErr) || undefined
                              }
                              aria-describedby={
                                backupEntityErr
                                  ? `${panelId}-err-backupBillingEntity`
                                  : undefined
                              }
                              onBlur={() => markTouched("backupBillingEntity")}
                              onChange={(event) => {
                                const value = event.currentTarget.value;
                                updateBackupBilling({ billingEntity: value });
                              }}
                            />
                          </FieldSlot>

                          <FieldSlot
                            id={`${panelId}-backupRegion`}
                            label="备用来源地区"
                            error={backupRegionErr}
                            errorId={`${panelId}-err-backupRegion`}
                          >
                            <Input
                              id={`${panelId}-backupRegion`}
                              type="text"
                              autoComplete="off"
                              value={draft.backupBilling.region}
                              disabled={controlsLocked}
                              aria-invalid={
                                Boolean(backupRegionErr) || undefined
                              }
                              aria-describedby={
                                backupRegionErr
                                  ? `${panelId}-err-backupRegion`
                                  : undefined
                              }
                              onBlur={() => markTouched("backupRegion")}
                              onChange={(event) => {
                                const value = event.currentTarget.value;
                                updateBackupBilling({ region: value });
                              }}
                            />
                          </FieldSlot>

                          <FieldSlot
                            id={`${panelId}-backupComplianceDomain`}
                            label="备用来源合规域"
                            error={backupDomainErr}
                            errorId={`${panelId}-err-backupComplianceDomain`}
                          >
                            <Input
                              id={`${panelId}-backupComplianceDomain`}
                              type="text"
                              autoComplete="off"
                              value={draft.backupBilling.complianceDomain}
                              disabled={controlsLocked}
                              aria-invalid={
                                Boolean(backupDomainErr) || undefined
                              }
                              aria-describedby={
                                backupDomainErr
                                  ? `${panelId}-err-backupComplianceDomain`
                                  : undefined
                              }
                              onBlur={() =>
                                markTouched("backupComplianceDomain")
                              }
                              onChange={(event) => {
                                const value = event.currentTarget.value;
                                updateBackupBilling({
                                  complianceDomain: value,
                                });
                              }}
                            />
                          </FieldSlot>

                          <FieldSlot
                            id={`${panelId}-backupFixedUsd`}
                            label="备用来源固定单次报价（美元）"
                            error={backupUsdErr}
                            errorId={`${panelId}-err-backupFixedUsd`}
                          >
                            <Input
                              id={`${panelId}-backupFixedUsd`}
                              type="text"
                              inputMode="decimal"
                              autoComplete="off"
                              placeholder="例如 0.02"
                              value={draft.backupFixedUsd}
                              disabled={controlsLocked}
                              aria-invalid={Boolean(backupUsdErr) || undefined}
                              aria-describedby={
                                backupUsdErr
                                  ? `${panelId}-err-backupFixedUsd`
                                  : undefined
                              }
                              onBlur={() => markTouched("backupFixedUsd")}
                              onChange={(event) => {
                                const value = event.currentTarget.value;
                                setDraft((current) => ({
                                  ...current,
                                  backupFixedUsd: value,
                                }));
                              }}
                            />
                          </FieldSlot>
                        </div>
                      </div>

                      {validation &&
                      validation.primaryMicros !== null &&
                      validation.backupMicros !== null ? (
                        <div className="fy-byok-backup-cost-delta">
                          <span>
                            费用差异：
                            {formatUsdMicrosDifference(
                              validation.primaryMicros,
                              validation.backupMicros,
                            )}
                          </span>
                          <span>
                            主 {formatUsdMicros(validation.primaryMicros)} / 备{" "}
                            {formatUsdMicros(validation.backupMicros)}
                          </span>
                        </div>
                      ) : null}

                      {validation && validation.mismatchErrors.length > 0 ? (
                        <InlineNotice tone="error">
                          <div className="fy-byok-backup-notice-body">
                            <strong>主备付款资料不一致</strong>
                            <ul className="fy-byok-backup-mismatch-list">
                              {validation.mismatchErrors.map((message) => (
                                <li key={message}>{message}</li>
                              ))}
                            </ul>
                          </div>
                        </InlineNotice>
                      ) : null}

                      <div className="fy-byok-backup-card">
                        <h4 className="fy-byok-backup-subheading">
                          授权额度上限与有效期
                        </h4>
                        <div className="fy-byok-backup-field-grid">
                          <FieldSlot
                            id={`${panelId}-capUsd`}
                            label="授权总额上限（美元）"
                            hint="正数且最高 10000 美元（最多 6 位小数）；这是授权额度上限，不是服务商账单，失败尝试不返还预留额度。"
                            hintId={`${panelId}-hint-capUsd`}
                            error={capUsdErr}
                            errorId={`${panelId}-err-capUsd`}
                          >
                            <Input
                              id={`${panelId}-capUsd`}
                              type="text"
                              inputMode="decimal"
                              autoComplete="off"
                              placeholder="例如 5.00"
                              value={draft.capUsd}
                              disabled={controlsLocked}
                              aria-invalid={Boolean(capUsdErr) || undefined}
                              aria-describedby={
                                capUsdErr
                                  ? `${panelId}-err-capUsd`
                                  : `${panelId}-hint-capUsd`
                              }
                              onBlur={() => markTouched("capUsd")}
                              onChange={(event) => {
                                const value = event.currentTarget.value;
                                setDraft((current) => ({
                                  ...current,
                                  capUsd: value,
                                }));
                              }}
                            />
                          </FieldSlot>

                          <div className="fy-control-field">
                            <label htmlFor={`${panelId}-expires`}>
                              授权有效期至
                            </label>
                            <Input
                              id={`${panelId}-expires`}
                              type="datetime-local"
                              value={draft.expiresAtInput}
                              disabled={controlsLocked}
                              aria-invalid={Boolean(expiresErr) || undefined}
                              aria-describedby={
                                expiresErr
                                  ? `${panelId}-err-expiresAtInput`
                                  : `${panelId}-hint-expiresAtInput`
                              }
                              onBlur={() => markTouched("expiresAtInput")}
                              onChange={(event) => {
                                const value = event.currentTarget.value;
                                setNowMs(Date.now());
                                setDraft((current) => ({
                                  ...current,
                                  expiresAtInput: value,
                                }));
                              }}
                            />
                            <div className="fy-byok-backup-presets">
                              {EXPIRY_PRESETS.map((preset) => (
                                <Button
                                  key={preset.label}
                                  disabled={controlsLocked}
                                  onClick={() => {
                                    const currentNow = Date.now();
                                    setNowMs(currentNow);
                                    const targetMs =
                                      currentNow + preset.offsetMs;
                                    setDraft((current) => ({
                                      ...current,
                                      expiresAtInput:
                                        formatLocalDateTimeInput(targetMs),
                                    }));
                                  }}
                                >
                                  {preset.label}
                                </Button>
                              ))}
                            </div>
                            <span
                              id={`${panelId}-hint-expiresAtInput`}
                              className="fy-byok-backup-hint"
                            >
                              须晚于当前时间且不超过未来 30 天。
                            </span>
                            {expiresErr ? (
                              <span
                                id={`${panelId}-err-expiresAtInput`}
                                className="fy-control-field-error"
                              >
                                {expiresErr}
                              </span>
                            ) : null}
                          </div>
                        </div>

                        {validation?.capBelowBackupWarning ? (
                          <InlineNotice tone="warning">
                            <div className="fy-byok-backup-notice-body">
                              <p>
                                当前授权总额上限低于备用来源的单次固定报价，实际发生故障时将无法预留单次备用额度。
                              </p>
                            </div>
                          </InlineNotice>
                        ) : null}
                      </div>

                      <div className="fy-byok-backup-consent">
                        <label
                          htmlFor={consentId}
                          className="fy-byok-backup-checkbox-row"
                          data-disabled={controlsLocked ? "true" : undefined}
                        >
                          <Checkbox
                            id={consentId}
                            checked={consentChecked}
                            disabled={controlsLocked}
                            onCheckedChange={(checked) => {
                              setConsentedDraftKey(
                                checked && currentDraftKey
                                  ? currentDraftKey
                                  : null,
                              );
                            }}
                          />
                          <span>
                            我已依据服务商合同核对主备来源的固定单次收费与同一付款人、组织、地区、合规域及相同模型，确认仅在
                            Codex
                            代理纯文本、无工具和附件、非流式且主端确定未发送时最多切换
                            1 条备用，已知悉 429
                            限流、认证失败、政策拒绝、已发送与结果未知一律禁止自动切换，且每次尝试保守占满备用单次报价、失败不返还（此为授权额度而非账单）。
                          </span>
                        </label>
                        {showAllErrors && validation?.fieldErrors.consent ? (
                          <span className="fy-control-field-error">
                            {validation.fieldErrors.consent}
                          </span>
                        ) : null}
                      </div>

                      <div className="fy-byok-backup-actions">
                        <Button
                          type="submit"
                          className="fy-control-button-primary"
                          disabled={saveDisabled}
                        >
                          {busyMode === "saving"
                            ? "保存中…"
                            : "保存并启用备用授权"}
                        </Button>
                      </div>
                    </form>
                  ) : null}
                </>
              )}

              <section
                className="fy-byok-backup-attempts"
                aria-labelledby={attemptsHeadingId}
              >
                <div className="fy-byok-backup-attempts-head">
                  <h4
                    id={attemptsHeadingId}
                    className="fy-byok-backup-subheading"
                  >
                    近期脱敏切换记录
                  </h4>
                  <Badge tone="neutral">{overview.attempts.length} 条</Badge>
                </div>
                <p className="fy-byok-backup-hint">
                  仅保留脱敏后的时间、来源、预留授权额度、授权版本与结果，不含密钥或请求正文；撤销授权后仍保留近期记录。
                </p>

                {overview.attempts.length === 0 ? (
                  <p className="fy-byok-backup-empty">暂无近期备用切换记录。</p>
                ) : (
                  <ol className="fy-byok-backup-attempt-list">
                    {overview.attempts.map((attempt) => {
                      const outcomeMeta = ATTEMPT_OUTCOME_META[attempt.outcome];
                      const primaryLabel = resolveAttemptSourceName(
                        attempt.primaryId,
                        sourceMap,
                      );
                      const backupLabel = resolveAttemptSourceName(
                        attempt.backupId,
                        sourceMap,
                      );
                      return (
                        <li
                          key={attempt.id}
                          className="fy-byok-backup-attempt-item"
                        >
                          <div className="fy-byok-backup-attempt-top">
                            <span className="fy-byok-backup-attempt-route">
                              {attempt.reservedUsdMicros === 0 ? (
                                primaryLabel + " · 未切换备用来源"
                              ) : (
                                <>
                                  {primaryLabel} → {backupLabel}
                                </>
                              )}
                            </span>
                            <Badge tone={outcomeMeta.tone}>
                              {outcomeMeta.label}
                            </Badge>
                          </div>
                          <div className="fy-byok-backup-attempt-details">
                            <span>
                              时间：{formatDisplayTimestamp(attempt.atMs)}
                            </span>
                            <span>
                              预留额度：
                              {formatUsdMicros(attempt.reservedUsdMicros)}
                            </span>
                            <span>核对编号 {attempt.id}</span>
                            <span>授权版本 {attempt.version}</span>
                          </div>
                        </li>
                      );
                    })}
                  </ol>
                )}
              </section>
            </>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
