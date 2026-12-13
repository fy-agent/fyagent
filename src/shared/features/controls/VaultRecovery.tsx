import {
  useEffect,
  useId,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
} from "react";
import { CredentialVaultPortError } from "../credential-vault";
import { Button } from "../../ui/Button";
import { Badge, Checkbox, InlineNotice } from "../../ui/primitives";

export type VaultRecoveryAction =
  | { kind: "retryNative" | "sessionOnly" }
  | { kind: "localVault"; revision: number }
  | {
      kind: "create";
      revision: number;
      passphrase: string;
      riskAcknowledged: true;
    }
  | { kind: "unlock"; revision: number; passphrase: string };

export interface VaultRecoveryProps {
  native: "ready" | "unavailable" | "locked" | "denied" | "missing";
  hasExisting: boolean;
  localBound?: boolean;
  requiresDisk: boolean;
  vault: {
    state: "absent" | "locked" | "unlocked" | "cooldown";
    revision: number;
    retryAfterSeconds: number;
  };
  onCancel: () => void;
  onAction: (action: VaultRecoveryAction) => Promise<void>;
}

interface RecoveryDraft {
  readonly contextKey: string;
  readonly secret: string;
  readonly confirm: string;
  readonly riskAcknowledged: boolean;
  readonly showCreate: boolean;
  readonly actionError: string | null;
}

const MIN_PASSPHRASE = 12;
const RISK_TEXT =
  "我知道主口令忘记后无法找回。拿到加密文件的人仍可能猜出口令。";
const INPUT_STYLE: CSSProperties = {
  width: "100%",
  boxSizing: "border-box",
  padding: "8px 10px",
  borderRadius: "8px",
  border: "1px solid var(--fy-border)",
  background: "var(--fy-surface-soft)",
  color: "var(--fy-text)",
  fontSize: "var(--fy-font-control)",
};
const CAPTION_STYLE: CSSProperties = {
  margin: 0,
  color: "var(--fy-text-secondary)",
  fontSize: "var(--fy-font-caption)",
};
const NATIVE_COPY: Record<
  Exclude<VaultRecoveryProps["native"], "ready">,
  readonly [string, string, string]
> = {
  unavailable: [
    "系统凭据不可用",
    "不可用",
    "无法使用系统钥匙串。你可以选择其他方式，也可以取消并保留草稿。",
  ],
  locked: ["系统钥匙串暂时锁定", "暂时锁定", "请先解锁系统钥匙串，再重试。"],
  denied: [
    "系统钥匙串权限被拒绝",
    "权限拒绝",
    "请允许 FyAgent 访问系统钥匙串，再重试。",
  ],
  missing: [
    "未找到已有凭据记录",
    "凭据不存在",
    "请检查系统钥匙串中的原有凭据，再重试。",
  ],
};
const VAULT_BADGE: Record<
  VaultRecoveryProps["vault"]["state"],
  readonly [string, "neutral" | "accent" | "warning"]
> = {
  absent: ["尚未创建本地加密仓", "neutral"],
  locked: ["本地加密仓已锁定", "warning"],
  cooldown: ["请稍后重试", "warning"],
  unlocked: ["本地加密仓已解锁", "accent"],
};
const ERROR_COPY: Record<VaultRecoveryAction["kind"], string> = {
  retryNative: "重试系统钥匙串未完成，已保留当前草稿，请稍后再试。",
  sessionOnly: "未能启用仅本次运行，已保留当前草稿，请改选其他方式。",
  localVault: "未能使用本地加密仓，已保留当前草稿，请稍后再试。",
  create: "创建本地加密仓未完成，已清除口令并保留当前草稿，请重新输入后再试。",
  unlock: "解锁本地加密仓未完成，已清除口令并保留当前草稿，请重新输入后再试。",
};

const emptyDraft = (contextKey: string): RecoveryDraft => ({
  contextKey,
  secret: "",
  confirm: "",
  riskAcknowledged: false,
  showCreate: false,
  actionError: null,
});

function PassphraseField(props: {
  label: string;
  autoComplete: "new-password" | "current-password";
  value: string;
  disabled: boolean;
  placeholder: string;
  onChange: (value: string) => void;
  onKeyDown?: (event: KeyboardEvent<HTMLInputElement>) => void;
}) {
  return (
    <label className="fy-control-field">
      {props.label}
      <input
        type="password"
        autoComplete={props.autoComplete}
        disabled={props.disabled}
        value={props.value}
        placeholder={props.placeholder}
        style={INPUT_STYLE}
        onChange={(e) => props.onChange(e.target.value)}
        onKeyDown={props.onKeyDown}
      />
    </label>
  );
}

export function VaultRecovery({
  native,
  hasExisting,
  localBound = false,
  requiresDisk,
  vault,
  onCancel,
  onAction,
}: VaultRecoveryProps) {
  const headingId = useId();
  const pendingRef = useRef(false);
  const mountedRef = useRef(true);
  const [submitting, setSubmitting] = useState<
    VaultRecoveryAction["kind"] | null
  >(null);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const canFallback = (localBound || native === "unavailable") && !hasExisting;
  const canCreate = canFallback && !localBound && vault.state === "absent";
  const isCooldown = canFallback && vault.state === "cooldown";
  const contextKey = `${native}:${hasExisting}:${localBound}:${vault.state}:${vault.revision}`;
  const [draft, setDraft] = useState<RecoveryDraft>(() =>
    emptyDraft(contextKey),
  );
  if (draft.contextKey !== contextKey) setDraft(emptyDraft(contextKey));
  const active =
    draft.contextKey === contextKey ? draft : emptyDraft(contextKey);
  const patch = (next: Partial<RecoveryDraft>) =>
    setDraft((prev) => ({
      ...(prev.contextKey === contextKey ? prev : emptyDraft(contextKey)),
      ...next,
    }));

  const busy = submitting !== null;
  const charCount = Array.from(active.secret).length;
  const secretValid =
    charCount >= MIN_PASSPHRASE && active.secret.trim().length > 0;
  const secretMatched =
    active.secret.length > 0 && active.secret === active.confirm;
  const createDisabled =
    busy ||
    !canCreate ||
    !secretValid ||
    !secretMatched ||
    !active.riskAcknowledged;
  const unlockDisabled =
    busy ||
    !canFallback ||
    vault.state !== "locked" ||
    active.secret.length === 0;

  const submitAction = async (action: VaultRecoveryAction) => {
    if (pendingRef.current || submitting !== null) return;
    if (action.kind !== "retryNative" && !canFallback) return;
    if (action.kind === "sessionOnly" && (requiresDisk || localBound)) return;
    if (action.kind === "localVault" && vault.state !== "unlocked") return;
    if (action.kind === "create" && createDisabled) return;
    if (action.kind === "unlock" && unlockDisabled) return;

    pendingRef.current = true;
    setSubmitting(action.kind);
    patch({
      actionError: null,
      ...(action.kind === "create" || action.kind === "unlock"
        ? { secret: "", confirm: "" }
        : {}),
    });
    try {
      await onAction(action);
    } catch (cause) {
      if (mountedRef.current) {
        const actionError =
          action.kind === "sessionOnly" &&
          cause instanceof CredentialVaultPortError &&
          cause.code === "stale"
            ? "试用状态已变化。已保留当前草稿，请核对后重新选择「仅本次运行试用」。"
            : ERROR_COPY[action.kind];
        setDraft((prev) => ({ ...prev, actionError }));
      }
    } finally {
      pendingRef.current = false;
      if (mountedRef.current) setSubmitting(null);
    }
  };

  const handleCancel = () => {
    if (pendingRef.current || submitting !== null) return;
    setDraft(emptyDraft(contextKey));
    onCancel();
  };

  const triggerUnlock = () =>
    void submitAction({
      kind: "unlock",
      revision: vault.revision,
      passphrase: active.secret,
    });
  if (native === "ready" && !localBound) return null;
  const [title, badgeText, detail] =
    native === "ready" || localBound
      ? [
          "此连接已使用本地加密仓",
          "已有绑定",
          "更新密钥时，请继续使用本地加密仓。更改保存方式需在加密凭据仓中单独确认。",
        ]
      : NATIVE_COPY[native];
  const retrySeconds = Math.max(0, Math.ceil(vault.retryAfterSeconds));
  const [vaultLabel, vaultTone] = VAULT_BADGE[vault.state];

  return (
    <section
      className="fy-feature-card"
      aria-labelledby={headingId}
      style={{ display: "grid", gap: "var(--fy-space-md)" }}
    >
      <div style={{ display: "grid", gap: "var(--fy-space-xs)" }}>
        <div className="fy-feature-card-meta">
          <h3
            id={headingId}
            style={{
              margin: 0,
              fontSize: "var(--fy-font-control)",
              color: "var(--fy-text)",
            }}
          >
            {hasExisting ? "保留已有凭据绑定" : title}
          </h3>
          <Badge tone={localBound ? "neutral" : "warning"}>
            {hasExisting ? "已有绑定" : badgeText}
          </Badge>
          {canFallback ? <Badge tone={vaultTone}>{vaultLabel}</Badge> : null}
        </div>
        <p style={CAPTION_STYLE}>
          {hasExisting
            ? "这个连接已在系统钥匙串中保存凭据。请恢复访问后重试，原有设置会保留。"
            : detail}
        </p>
        {canFallback && !requiresDisk ? (
          <p style={CAPTION_STYLE}>
            临时试用只可用来获取模型和测试连接。锁屏或退出后，临时密钥会自动清除。
          </p>
        ) : null}
      </div>

      {canFallback && requiresDisk ? (
        <InlineNotice tone="warning">
          目标软件需要将密钥写入磁盘，无法使用临时密钥。
        </InlineNotice>
      ) : null}
      {isCooldown ? (
        <InlineNotice tone="warning">
          {retrySeconds > 0
            ? `解锁失败次数过多，请等待 ${retrySeconds} 秒后再试。`
            : "解锁失败次数过多，请稍后再试。"}
        </InlineNotice>
      ) : null}
      {active.actionError ? (
        <div aria-live="assertive">
          <InlineNotice tone="error">{active.actionError}</InlineNotice>
        </div>
      ) : null}

      <div className="fy-feature-actions">
        {!localBound ? (
          <Button
            className={canFallback ? undefined : "fy-control-button-primary"}
            disabled={busy}
            onClick={() => void submitAction({ kind: "retryNative" })}
          >
            {submitting === "retryNative" ? "重试中…" : "重试系统钥匙串"}
          </Button>
        ) : null}
        {canCreate ? (
          <Button
            className="fy-control-button-primary"
            disabled={busy}
            aria-expanded={active.showCreate}
            onClick={() =>
              patch({
                showCreate: !active.showCreate,
                actionError: null,
                ...(active.showCreate
                  ? { secret: "", confirm: "", riskAcknowledged: false }
                  : {}),
              })
            }
          >
            {active.showCreate ? "收起口令设置" : "创建本地加密仓"}
          </Button>
        ) : null}
        {canFallback && vault.state === "unlocked" ? (
          <Button
            className="fy-control-button-primary"
            disabled={busy}
            onClick={() =>
              void submitAction({
                kind: "localVault",
                revision: vault.revision,
              })
            }
          >
            {submitting === "localVault" ? "提交中…" : "使用本地加密仓"}
          </Button>
        ) : null}
        {canFallback ? (
          <Button
            disabled={busy || requiresDisk || localBound}
            onClick={() => void submitAction({ kind: "sessionOnly" })}
          >
            {submitting === "sessionOnly" ? "提交中…" : "仅本次运行试用"}
          </Button>
        ) : null}
        <Button disabled={busy} onClick={handleCancel}>
          取消并保留草稿
        </Button>
      </div>

      {canCreate && active.showCreate ? (
        <div style={{ display: "grid", gap: "var(--fy-space-sm)" }}>
          <PassphraseField
            label="主口令"
            autoComplete="new-password"
            disabled={busy}
            value={active.secret}
            placeholder="至少 12 个字符，支持长口令与粘贴"
            onChange={(secret) => patch({ secret, actionError: null })}
          />
          <PassphraseField
            label="确认主口令"
            autoComplete="new-password"
            disabled={busy}
            value={active.confirm}
            placeholder="再次输入主口令"
            onChange={(confirm) => patch({ confirm, actionError: null })}
          />
          {active.secret.length > 0 && !secretValid ? (
            <p style={CAPTION_STYLE}>
              {charCount < MIN_PASSPHRASE
                ? "主口令至少需要 12 个字符。"
                : "主口令不能全为空白字符。"}
            </p>
          ) : null}
          {active.confirm.length > 0 && !secretMatched ? (
            <p style={CAPTION_STYLE}>两次输入的主口令不一致。</p>
          ) : null}
          <label
            className="fy-feature-check"
            style={{ cursor: busy ? "not-allowed" : "pointer" }}
          >
            <Checkbox
              label={RISK_TEXT}
              checked={active.riskAcknowledged}
              disabled={busy}
              onCheckedChange={(checked) =>
                patch({ riskAcknowledged: Boolean(checked) })
              }
            />
            <span>{RISK_TEXT}</span>
          </label>
          <div className="fy-feature-actions">
            <Button
              className="fy-control-button-primary"
              disabled={createDisabled}
              onClick={() =>
                void submitAction({
                  kind: "create",
                  revision: vault.revision,
                  passphrase: active.secret,
                  riskAcknowledged: true,
                })
              }
            >
              {submitting === "create" ? "创建中…" : "确认创建本地加密仓"}
            </Button>
          </div>
        </div>
      ) : null}

      {canFallback &&
      (vault.state === "locked" || vault.state === "cooldown") ? (
        <div style={{ display: "grid", gap: "var(--fy-space-sm)" }}>
          <PassphraseField
            label="主口令"
            autoComplete="current-password"
            disabled={busy || isCooldown}
            value={active.secret}
            placeholder="输入本地加密仓主口令"
            onChange={(secret) => patch({ secret, actionError: null })}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !unlockDisabled) {
                e.preventDefault();
                triggerUnlock();
              }
            }}
          />
          <div className="fy-feature-actions">
            <Button
              className="fy-control-button-primary"
              disabled={unlockDisabled}
              onClick={triggerUnlock}
            >
              {submitting === "unlock" ? "解锁中…" : "解锁本地加密仓"}
            </Button>
          </div>
        </div>
      ) : null}
    </section>
  );
}
