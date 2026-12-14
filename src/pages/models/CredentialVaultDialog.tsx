import {
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  type FormEvent,
} from "react";

import {
  CREDENTIAL_VAULT_MAX_IDLE_MINUTES,
  CREDENTIAL_VAULT_MIN_IDLE_MINUTES,
  CREDENTIAL_VAULT_MIN_PASSPHRASE_LENGTH,
  classifyCredentialVaultError,
  createCredentialVaultOperationId,
  credentialVaultErrorNotice,
  type CredentialVaultAction,
  type CredentialVaultConnectionStorage,
  type CredentialVaultNativeState,
  type CredentialVaultState,
  type CredentialVaultStatus,
} from "../../shared/features/credential-vault";
import { useFeatures } from "../../shared/features/provider";
import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { usePersistentVisibility } from "../../shared/ui/PersistentSurface";
import {
  Badge,
  Checkbox,
  InlineNotice,
  Input,
  SecretInput,
  Spinner,
} from "../../shared/ui/primitives";
import {
  FieldFeedback,
  focusControl,
  ModelsSection,
  type Notice,
} from "./feedback";
import "./CredentialVaultDialog.css";

export interface CredentialVaultDialogProps {
  open: boolean;
  originRef: DialogOriginRef;
  onOpenChange: (open: boolean) => void;
}

const NATIVE_STATE_LABELS: Readonly<
  Record<
    CredentialVaultNativeState,
    { label: string; tone: "accent" | "warning" | "neutral"; hint: string }
  >
> = {
  ready: {
    label: "可用",
    tone: "accent",
    hint: "系统钥匙串正常可用。",
  },
  unavailable: {
    label: "不可用",
    tone: "warning",
    hint: "当前环境无法使用系统钥匙串，可使用本地加密凭据仓保存 API Key 和自定义敏感请求头。",
  },
  locked: {
    label: "已锁定",
    tone: "warning",
    hint: "系统钥匙串当前已锁定，请先在系统中解锁钥匙串后再刷新状态。",
  },
  denied: {
    label: "拒绝访问",
    tone: "warning",
    hint: "系统钥匙串拒绝访问，请在系统设置中允许 FyAgent 访问钥匙串后再刷新状态。",
  },
  missing: {
    label: "未检测到",
    tone: "warning",
    hint: "未检测到系统钥匙串服务，请先检查系统服务后再刷新状态。",
  },
};

const VAULT_STATE_LABELS: Readonly<
  Record<
    CredentialVaultState,
    { label: string; tone: "accent" | "warning" | "neutral" }
  >
> = {
  absent: { label: "未创建", tone: "neutral" },
  locked: { label: "已锁定", tone: "neutral" },
  unlocked: { label: "已解锁", tone: "accent" },
  cooldown: { label: "冷却中", tone: "warning" },
};

const STORAGE_LABELS: Readonly<
  Record<
    CredentialVaultConnectionStorage,
    { label: string; tone: "accent" | "neutral" }
  >
> = {
  native: { label: "系统钥匙串", tone: "accent" },
  localVault: { label: "本地加密仓", tone: "neutral" },
  wrapped: { label: "系统包装密钥", tone: "accent" },
};

function formatWaitDuration(seconds: number): string {
  if (seconds <= 0) return "即将结束";
  const mins = Math.floor(seconds / 60);
  const rem = seconds % 60;
  if (mins <= 0) return `${rem} 秒`;
  if (rem === 0) return `${mins} 分钟`;
  return `${mins} 分 ${rem} 秒`;
}

function clampIdleMinutes(seconds: number): number {
  const mins = Math.round(seconds / 60);
  if (!Number.isFinite(mins) || mins < CREDENTIAL_VAULT_MIN_IDLE_MINUTES) {
    return 15;
  }
  return Math.min(CREDENTIAL_VAULT_MAX_IDLE_MINUTES, mins);
}

function connectionDisplayName(
  status: CredentialVaultStatus,
  providerId: string,
): string {
  const found = status.connections.find(
    (item) => item.providerId === providerId,
  );
  if (found && found.name.trim().length > 0) {
    return `${found.name} (${providerId})`;
  }
  return providerId;
}

export function CredentialVaultDialog({
  open,
  originRef,
  onOpenChange,
}: CredentialVaultDialogProps) {
  const { ports } = useFeatures();
  const visible = usePersistentVisibility();
  const idPrefix = useId();

  const [status, setStatus] = useState<CredentialVaultStatus | null>(null);
  const [loadingInitial, setLoadingInitial] = useState(false);
  const [busyLabel, setBusyLabel] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<Notice | null>(null);

  // Ephemeral passphrase states: live strictly in component memory and are
  // cleared on error, completion, close, hide, or unmount.
  const [unlockPassphrase, setUnlockPassphrase] = useState("");
  const [createPassphrase, setCreatePassphrase] = useState("");
  const [createConfirm, setCreateConfirm] = useState("");
  const [createRiskAck, setCreateRiskAck] = useState(false);

  const [changeOpen, setChangeOpen] = useState(false);
  const [changePassphrase, setChangePassphrase] = useState("");
  const [changeConfirm, setChangeConfirm] = useState("");
  const [changeRiskAck, setChangeRiskAck] = useState(false);

  const [idleMinutesInput, setIdleMinutesInput] = useState("15");
  const [confirmingMigrationTarget, setConfirmingMigrationTarget] = useState<
    { kind: "pending" } | { kind: "connection"; providerId: string } | null
  >(null);
  const [resetAck, setResetAck] = useState(false);
  const [dismissedResetId, setDismissedResetId] = useState<string | null>(null);

  const activeSession = open && visible;
  const [prevActiveSession, setPrevActiveSession] = useState(activeSession);
  if (prevActiveSession !== activeSession) {
    setPrevActiveSession(activeSession);
    if (!activeSession) {
      setUnlockPassphrase("");
      setCreatePassphrase("");
      setCreateConfirm("");
      setChangePassphrase("");
      setChangeConfirm("");
    }
  }

  const aliveRef = useRef(true);
  const actionLockRef = useRef(false);
  const requestGenRef = useRef(0);
  const initialLoadStartedRef = useRef(false);
  const statusRef = useRef<CredentialVaultStatus | null>(null);

  const createPassRef = useRef<HTMLInputElement>(null);
  const unlockPassRef = useRef<HTMLInputElement>(null);
  const changePassRef = useRef<HTMLInputElement>(null);
  const idleInputRef = useRef<HTMLInputElement>(null);

  const clearAllPassphrases = useCallback(() => {
    setUnlockPassphrase("");
    setCreatePassphrase("");
    setCreateConfirm("");
    setChangePassphrase("");
    setChangeConfirm("");
  }, []);

  const syncAfterStatus = useCallback(
    (next: CredentialVaultStatus, prev: CredentialVaultStatus | null) => {
      if (next.vault.idleSeconds >= 60) {
        setIdleMinutesInput(String(clampIdleMinutes(next.vault.idleSeconds)));
      }
      if (next.vault.state !== "unlocked") {
        setChangeOpen(false);
        setChangeRiskAck(false);
      }
      if (next.vault.state !== "absent") {
        setCreateRiskAck(false);
      }
      if (
        prev &&
        (prev.vault.revision !== next.vault.revision ||
          prev.native !== next.native ||
          prev.vault.state !== next.vault.state ||
          prev.pendingMigration?.operationId !==
            next.pendingMigration?.operationId)
      ) {
        setConfirmingMigrationTarget(null);
      }
      if (
        !next.reset ||
        next.reset.confirmationId !== prev?.reset?.confirmationId
      ) {
        setResetAck(false);
        if (next.reset && next.reset.confirmationId !== dismissedResetId) {
          setDismissedResetId(null);
        }
      }
    },
    [dismissedResetId],
  );

  const applyStatus = useCallback(
    (next: CredentialVaultStatus) => {
      const prev = statusRef.current;
      statusRef.current = next;
      setStatus(next);
      syncAfterStatus(next, prev);
    },
    [syncAfterStatus],
  );

  const fetchStatus = useCallback(
    async (options: { initial?: boolean } = {}) => {
      if (actionLockRef.current || !aliveRef.current) return;
      actionLockRef.current = true;
      const gen = ++requestGenRef.current;
      if (options.initial) {
        setLoadingInitial(true);
      } else {
        setBusyLabel("正在刷新状态...");
      }
      setFeedback(null);
      try {
        const next = await ports.credentialVault.status();
        if (!aliveRef.current || gen !== requestGenRef.current) return;
        applyStatus(next);
      } catch (error) {
        if (!aliveRef.current || gen !== requestGenRef.current) return;
        const code = classifyCredentialVaultError(error);
        const copy = credentialVaultErrorNotice(code);
        setFeedback({
          tone: "error",
          title: copy.title,
          description: copy.description,
        });
      } finally {
        actionLockRef.current = false;
        if (aliveRef.current) {
          setLoadingInitial(false);
          setBusyLabel(null);
        }
      }
    },
    [applyStatus, ports.credentialVault],
  );

  useEffect(() => {
    aliveRef.current = true;
    if (!open) {
      initialLoadStartedRef.current = false;
      return () => {
        aliveRef.current = false;
      };
    }
    if (!initialLoadStartedRef.current) {
      initialLoadStartedRef.current = true;
      void fetchStatus({ initial: true });
    }
    const handleVisibility = () => {
      if (document.hidden) {
        clearAllPassphrases();
      }
    };
    document.addEventListener("visibilitychange", handleVisibility);
    return () => {
      document.removeEventListener("visibilitychange", handleVisibility);
      aliveRef.current = false;
    };
  }, [clearAllPassphrases, fetchStatus, open]);

  const handleOpenChange = useCallback(
    (nextOpen: boolean) => {
      if (!nextOpen) {
        requestGenRef.current += 1;
        clearAllPassphrases();
        setCreateRiskAck(false);
        setChangeRiskAck(false);
        setChangeOpen(false);
        setConfirmingMigrationTarget(null);
        setResetAck(false);
      }
      onOpenChange(nextOpen);
    },
    [clearAllPassphrases, onOpenChange],
  );

  const runAction = useCallback(
    async (
      action: CredentialVaultAction,
      options: {
        label: string;
        verifySuccess: (verified: CredentialVaultStatus) => Notice | null;
        onSuccess?: () => void;
      },
    ) => {
      if (actionLockRef.current || !aliveRef.current) return;
      actionLockRef.current = true;
      const gen = ++requestGenRef.current;
      setBusyLabel(options.label);
      setFeedback(null);
      let performed = false;
      try {
        const result = await ports.credentialVault.perform(action);
        performed = true;
        if (!aliveRef.current || gen !== requestGenRef.current) return;
        applyStatus(result);
        try {
          const verified = await ports.credentialVault.status();
          if (!aliveRef.current || gen !== requestGenRef.current) return;
          applyStatus(verified);
          const notice = options.verifySuccess(verified);
          if (notice) setFeedback(notice);
        } catch {
          if (!aliveRef.current || gen !== requestGenRef.current) return;
          setFeedback({
            tone: "warning",
            title: "操作已提交，但刷新最新状态失败",
            description: "请点击「刷新状态」核对最新结果，无需重复提交。",
          });
        }
        options.onSuccess?.();
      } catch (error) {
        if (!aliveRef.current || gen !== requestGenRef.current) return;
        const code = classifyCredentialVaultError(error);
        const copy = credentialVaultErrorNotice(code);
        setFeedback({
          tone: "error",
          title: copy.title,
          description: copy.description,
        });
        if (!performed && code !== "native_only") {
          try {
            const refreshed = await ports.credentialVault.status();
            if (!aliveRef.current || gen !== requestGenRef.current) return;
            applyStatus(refreshed);
          } catch {
            // Keep the action error visible when follow-up status check fails.
          }
        }
      } finally {
        clearAllPassphrases();
        actionLockRef.current = false;
        if (aliveRef.current) {
          setBusyLabel(null);
        }
      }
    },
    [applyStatus, clearAllPassphrases, ports.credentialVault],
  );

  const busy = loadingInitial || busyLabel !== null;

  const handleCreateSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (!status || busy) return;
    if (status.native !== "unavailable" || status.vault.state !== "absent") {
      clearAllPassphrases();
      setFeedback({
        tone: "error",
        title: "当前状态不支持新建本地加密仓",
        description: "请先刷新状态核对当前凭据存储情况。",
      });
      return;
    }
    const passphrase = createPassphrase;
    const confirm = createConfirm;
    if (
      Array.from(passphrase).length < CREDENTIAL_VAULT_MIN_PASSPHRASE_LENGTH
    ) {
      clearAllPassphrases();
      setFeedback({
        tone: "error",
        title: "主口令长度不足",
        description: "主口令至少需要 12 个字符，请重新输入。",
      });
      focusControl(createPassRef.current);
      return;
    }
    if (passphrase !== confirm) {
      clearAllPassphrases();
      setFeedback({
        tone: "error",
        title: "两次输入的主口令不一致",
        description: "请重新输入并确认主口令。",
      });
      focusControl(createPassRef.current);
      return;
    }
    if (!createRiskAck) {
      clearAllPassphrases();
      setFeedback({
        tone: "error",
        title: "需要先勾选风险确认",
        description: "请先阅读并勾选主口令风险确认，再重新输入主口令创建。",
      });
      focusControl(createPassRef.current);
      return;
    }
    const operationId = createCredentialVaultOperationId();
    await runAction(
      {
        kind: "create",
        operationId,
        revision: status.vault.revision,
        passphrase,
        riskAcknowledged: true,
      },
      {
        label: "正在创建本地加密仓...",
        verifySuccess: (verified) =>
          verified.vault.state === "locked"
            ? {
                tone: "info",
                title: "本地加密仓已创建并保持锁定",
                description: "请输入主口令解锁后再保存或管理受管凭据。",
              }
            : {
                tone: "warning",
                title: "本地加密仓状态已更新",
                description: "请查看上方当前状态并按提示继续操作。",
              },
        onSuccess: () => setCreateRiskAck(false),
      },
    );
  };

  const handleUnlockSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (!status || busy || status.vault.state !== "locked") return;
    const passphrase = unlockPassphrase;
    if (passphrase.length === 0) {
      clearAllPassphrases();
      setFeedback({
        tone: "error",
        title: "请输入主口令",
        description: "输入创建本地加密仓时设置的主口令后再解锁。",
      });
      focusControl(unlockPassRef.current);
      return;
    }
    await runAction(
      { kind: "unlock", passphrase },
      {
        label: "正在解锁加密仓...",
        verifySuccess: (verified) =>
          verified.vault.state === "unlocked"
            ? {
                tone: "info",
                title: "本地加密仓已解锁",
              }
            : {
                tone: "warning",
                title: "本地加密仓仍未解锁",
                description: "请查看当前状态后再试。",
              },
      },
    );
  };

  const handleChangePassphraseSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (!status || busy || status.vault.state !== "unlocked") return;
    if (status.pendingMigration !== null) {
      clearAllPassphrases();
      setFeedback({
        tone: "error",
        ...credentialVaultErrorNotice("migration_pending"),
      });
      return;
    }
    const passphrase = changePassphrase;
    const confirm = changeConfirm;
    if (
      Array.from(passphrase).length < CREDENTIAL_VAULT_MIN_PASSPHRASE_LENGTH
    ) {
      clearAllPassphrases();
      setFeedback({
        tone: "error",
        title: "新主口令长度不足",
        description: "新主口令至少需要 12 个字符，请重新输入。",
      });
      focusControl(changePassRef.current);
      return;
    }
    if (passphrase !== confirm) {
      clearAllPassphrases();
      setFeedback({
        tone: "error",
        title: "两次输入的新主口令不一致",
        description: "请重新输入并确认新主口令。",
      });
      focusControl(changePassRef.current);
      return;
    }
    if (!changeRiskAck) {
      clearAllPassphrases();
      setFeedback({
        tone: "error",
        title: "需要先勾选风险确认",
        description: "请先阅读并勾选新主口令风险确认，再重新输入更新。",
      });
      focusControl(changePassRef.current);
      return;
    }
    const operationId = createCredentialVaultOperationId();
    await runAction(
      {
        kind: "changePassphrase",
        operationId,
        revision: status.vault.revision,
        passphrase,
        riskAcknowledged: true,
      },
      {
        label: "正在更新主口令...",
        verifySuccess: () => ({
          tone: "info",
          title: "主口令已更新",
          description: "下次解锁时请使用新主口令。",
        }),
        onSuccess: () => {
          setChangeRiskAck(false);
          setChangeOpen(false);
        },
      },
    );
  };

  const handleSetIdleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (!status || busy || status.vault.state !== "unlocked") return;
    const trimmed = idleMinutesInput.trim();
    if (!/^\d+$/u.test(trimmed)) {
      setFeedback({
        tone: "error",
        title: "空闲时长无效",
        description: "请输入 1 至 60 之间的整数分钟。",
      });
      focusControl(idleInputRef.current);
      return;
    }
    const minutes = Number(trimmed);
    if (
      !Number.isSafeInteger(minutes) ||
      minutes < CREDENTIAL_VAULT_MIN_IDLE_MINUTES ||
      minutes > CREDENTIAL_VAULT_MAX_IDLE_MINUTES
    ) {
      setFeedback({
        tone: "error",
        title: "空闲时长超出范围",
        description: "空闲自动锁定时长须在 1 至 60 分钟之间。",
      });
      focusControl(idleInputRef.current);
      return;
    }
    await runAction(
      { kind: "setIdle", seconds: minutes * 60 },
      {
        label: "正在更新空闲时长...",
        verifySuccess: (verified) => ({
          tone: "info",
          title: `本次空闲自动锁定已设为 ${clampIdleMinutes(verified.vault.idleSeconds)} 分钟`,
        }),
      },
    );
  };

  const handleLock = () => {
    if (!status || busy || status.vault.state !== "unlocked") return;
    void runAction(
      { kind: "lock" },
      {
        label: "正在锁定加密仓...",
        verifySuccess: (verified) =>
          verified.vault.state === "locked"
            ? { tone: "info", title: "本地加密仓已锁定" }
            : {
                tone: "warning",
                title: "请检查加密仓当前锁定状态",
              },
      },
    );
  };

  const handleClearSession = () => {
    if (!status || busy || !status.hasSession) return;
    void runAction(
      { kind: "clearSession" },
      {
        label: "正在清除临时密钥...",
        verifySuccess: (verified) =>
          !verified.hasSession
            ? { tone: "info", title: "已清除本次运行的临时密钥" }
            : {
                tone: "warning",
                title: "仍有临时密钥驻留，请刷新核对",
              },
      },
    );
  };

  const handlePrepareReset = () => {
    if (!status || busy || status.vault.state === "absent") return;
    setDismissedResetId(null);
    setResetAck(false);
    void runAction(
      { kind: "prepareReset" },
      {
        label: "正在统计受影响范围...",
        verifySuccess: (verified) =>
          verified.reset
            ? {
                tone: "warning",
                title: "已生成重置影响清单，请仔细核对后再确认",
              }
            : {
                tone: "warning",
                title: "未能获取重置清单，请刷新状态后重试",
              },
      },
    );
  };

  const handleConfirmReset = () => {
    if (!status || !status.reset || busy || !resetAck) return;
    const { confirmationId, expectedRevision } = status.reset;
    const operationId = createCredentialVaultOperationId();
    void runAction(
      {
        kind: "reset",
        operationId,
        revision: expectedRevision,
        confirmationId,
        acknowledged: true,
      },
      {
        label: "正在重置本地加密仓...",
        verifySuccess: (verified) =>
          verified.vault.state === "absent"
            ? {
                tone: "info",
                title: "本地加密仓已重置，旧凭据引用已失效",
                description:
                  "本地重置不会在服务商处撤销 API Key，如需停用请前往服务商控制台操作。",
              }
            : {
                tone: "warning",
                title: "重置后状态已更新，请核对上方结果",
              },
        onSuccess: () => {
          setResetAck(false);
          setDismissedResetId(null);
        },
      },
    );
  };

  const handleConfirmMigratePending = () => {
    if (!status || !status.pendingMigration || busy) return;
    if (status.native !== "ready" || status.vault.state !== "unlocked") return;
    const { providerId, revision, operationId } = status.pendingMigration;
    void runAction(
      {
        kind: "migrate",
        operationId,
        revision,
        providerId,
      },
      {
        label: "正在恢复迁回系统钥匙串...",
        verifySuccess: (verified) =>
          verified.pendingMigration === null
            ? {
                tone: "info",
                title: `已完成「${connectionDisplayName(verified, providerId)}」的迁移`,
              }
            : {
                tone: "warning",
                title: "迁移尚未全部结束，请核对下方待续迁移状态",
              },
        onSuccess: () => setConfirmingMigrationTarget(null),
      },
    );
  };

  const handleConfirmMigrateConnection = (providerId: string) => {
    if (!status || busy) return;
    if (
      status.native !== "ready" ||
      status.vault.state !== "unlocked" ||
      status.pendingMigration !== null
    ) {
      return;
    }
    const operationId = createCredentialVaultOperationId();
    void runAction(
      {
        kind: "migrate",
        operationId,
        revision: status.vault.revision,
        providerId,
      },
      {
        label: "正在迁回系统钥匙串...",
        verifySuccess: (verified) => {
          const updated = verified.connections.find(
            (item) => item.providerId === providerId,
          );
          if (
            verified.pendingMigration === null &&
            updated &&
            updated.storage !== "localVault"
          ) {
            return {
              tone: "info",
              title: `已将「${connectionDisplayName(verified, providerId)}」迁回系统钥匙串`,
            };
          }
          return {
            tone: "warning",
            title: "迁移状态已更新，请核对连接列表",
          };
        },
        onSuccess: () => setConfirmingMigrationTarget(null),
      },
    );
  };

  const activeReset =
    status?.reset && status.reset.confirmationId !== dismissedResetId
      ? status.reset
      : null;

  const nativeMeta = status ? NATIVE_STATE_LABELS[status.native] : null;
  const vaultMeta = status ? VAULT_STATE_LABELS[status.vault.state] : null;

  return (
    <Dialog
      open={open}
      onOpenChange={handleOpenChange}
      originRef={originRef}
      title="本地加密凭据仓"
      size="comfortable"
      exitContent="clear"
      actions={<Button onClick={() => handleOpenChange(false)}>关闭</Button>}
    >
      <div className="fy-vault-body" data-testid="credential-vault-panel">
        <FieldFeedback notice={feedback} />

        {loadingInitial && !status ? (
          <div className="fy-vault-loading">
            <Spinner label="正在读取凭据仓状态" />
            <span>正在读取凭据仓状态</span>
          </div>
        ) : !status ? (
          <div className="fy-vault-actions">
            <Button
              disabled={busy}
              onClick={() => void fetchStatus({ initial: false })}
            >
              刷新状态
            </Button>
          </div>
        ) : (
          <>
            <div className="fy-vault-toolbar">
              <Button
                disabled={busy}
                onClick={() => void fetchStatus({ initial: false })}
              >
                {busyLabel === "正在刷新状态..." ? busyLabel : "刷新状态"}
              </Button>
              {status.vault.state === "unlocked" ? (
                <Button disabled={busy} onClick={handleLock}>
                  立即锁仓
                </Button>
              ) : null}
              {status.hasSession ? (
                <Button disabled={busy} onClick={handleClearSession}>
                  清除本次临时密钥
                </Button>
              ) : null}
              {busyLabel && busyLabel !== "正在刷新状态..." ? (
                <span className="fy-vault-hint" role="status">
                  {busyLabel}
                </span>
              ) : null}
            </div>

            <div className="fy-models-status-grid">
              <div className="fy-models-status-item">
                <span>系统钥匙串</span>
                <div>
                  <Badge tone={nativeMeta?.tone ?? "neutral"}>
                    {nativeMeta?.label}
                  </Badge>
                </div>
              </div>
              <div className="fy-models-status-item">
                <span>本地加密仓</span>
                <div>
                  <Badge tone={vaultMeta?.tone ?? "neutral"}>
                    {vaultMeta?.label}
                  </Badge>
                </div>
                {status.vault.state !== "absent" ? (
                  <strong>已保存 {status.vault.entries} 项受管凭据</strong>
                ) : null}
              </div>
              <div className="fy-models-status-item">
                <span>本次临时密钥</span>
                <strong>
                  {status.hasSession ? "有（仅驻留当前内存）" : "无"}
                </strong>
              </div>
            </div>

            {status.native !== "ready" && nativeMeta ? (
              <InlineNotice tone="warning">{nativeMeta.hint}</InlineNotice>
            ) : null}

            {status.wrappingRevision !== null ? (
              <InlineNotice tone="info">
                当前平台支持系统包装密钥，后续新建受管连接时可按需选用，以减少系统钥匙串重复授权提示。
              </InlineNotice>
            ) : null}

            {status.pendingMigration !== null ? (
              <ModelsSection
                title="有未完成的凭据迁移"
                invalid
                testId="credential-vault-pending-migration"
              >
                <p className="fy-vault-hint">
                  连接「
                  {connectionDisplayName(
                    status,
                    status.pendingMigration.providerId,
                  )}
                  」上次迁回系统钥匙串中断。为避免状态冲突，请先继续完成这项迁移，再执行其他变更。
                </p>
                {status.native !== "ready" ? (
                  <p className="fy-vault-hint">
                    系统钥匙串当前不可用，请恢复系统钥匙串并点击「刷新状态」后再继续迁移。
                  </p>
                ) : status.vault.state !== "unlocked" ? (
                  <p className="fy-vault-hint">
                    请先解锁本地加密仓，再继续完成这项迁移。
                  </p>
                ) : confirmingMigrationTarget?.kind === "pending" ? (
                  <div className="fy-vault-inline-confirm">
                    <p>
                      确认按原迁移记录继续将「
                      {connectionDisplayName(
                        status,
                        status.pendingMigration.providerId,
                      )}
                      」迁回系统钥匙串？
                    </p>
                    <div className="fy-vault-actions">
                      <Button
                        className="fy-control-button-primary"
                        disabled={busy}
                        onClick={handleConfirmMigratePending}
                      >
                        确认迁回
                      </Button>
                      <Button
                        disabled={busy}
                        onClick={() => setConfirmingMigrationTarget(null)}
                      >
                        取消
                      </Button>
                    </div>
                  </div>
                ) : (
                  <div className="fy-vault-actions">
                    <Button
                      className="fy-control-button-primary"
                      disabled={busy}
                      onClick={() =>
                        setConfirmingMigrationTarget({ kind: "pending" })
                      }
                    >
                      继续迁回系统钥匙串
                    </Button>
                  </div>
                )}
              </ModelsSection>
            ) : null}

            {status.vault.state === "absent" ? (
              status.native === "unavailable" ? (
                <ModelsSection title="创建本地加密仓">
                  <p className="fy-vault-hint">
                    仅保存 API Key
                    和自定义敏感请求头，不保存订阅登录令牌。创建完成后加密仓会保持锁定，需手动输入主口令解锁。
                  </p>
                  <form
                    className="fy-vault-form"
                    noValidate
                    onSubmit={handleCreateSubmit}
                  >
                    <label
                      className="fy-control-field"
                      htmlFor={`${idPrefix}-create-pass`}
                    >
                      主口令（至少 12 个字符）
                      <SecretInput
                        ref={createPassRef}
                        id={`${idPrefix}-create-pass`}
                        value={createPassphrase}
                        onChange={(e) => setCreatePassphrase(e.target.value)}
                        placeholder="输入至少 12 个字符的主口令（支持长口令与粘贴）"
                        autoComplete="new-password"
                        spellCheck={false}
                        autoCapitalize="off"
                        autoCorrect="off"
                        disabled={busy}
                      />
                    </label>
                    <label
                      className="fy-control-field"
                      htmlFor={`${idPrefix}-create-confirm`}
                    >
                      确认主口令
                      <SecretInput
                        id={`${idPrefix}-create-confirm`}
                        value={createConfirm}
                        onChange={(e) => setCreateConfirm(e.target.value)}
                        placeholder="再次输入主口令"
                        autoComplete="new-password"
                        spellCheck={false}
                        autoCapitalize="off"
                        autoCorrect="off"
                        disabled={busy}
                      />
                    </label>
                    <label className="fy-vault-checkbox-row">
                      <Checkbox
                        checked={createRiskAck}
                        onCheckedChange={setCreateRiskAck}
                        disabled={busy}
                      />
                      <span>
                        我已知晓：主口令仅用于本机解密，忘记后无法找回；本地加密仓文件离线副本仍存在口令猜解风险。
                      </span>
                    </label>
                    <div className="fy-vault-actions">
                      <Button
                        type="submit"
                        className="fy-control-button-primary"
                        disabled={busy || status.pendingMigration !== null}
                      >
                        创建本地加密仓
                      </Button>
                    </div>
                  </form>
                </ModelsSection>
              ) : (
                <ModelsSection title="本地加密仓">
                  <p className="fy-vault-hint">
                    {status.native === "ready"
                      ? "系统钥匙串当前可用，默认直接由系统钥匙串保存受管凭据，无需创建本地加密仓。"
                      : "当前系统钥匙串处于锁定、拒权或服务缺失状态。请先处理系统钥匙串并点击「刷新状态」，不要静默切换存储仓。"}
                  </p>
                </ModelsSection>
              )
            ) : null}

            {status.vault.state === "locked" ? (
              <ModelsSection title="解锁本地加密仓">
                <form
                  className="fy-vault-form"
                  noValidate
                  onSubmit={handleUnlockSubmit}
                >
                  <label
                    className="fy-control-field"
                    htmlFor={`${idPrefix}-unlock-pass`}
                  >
                    主口令
                    <SecretInput
                      ref={unlockPassRef}
                      id={`${idPrefix}-unlock-pass`}
                      value={unlockPassphrase}
                      onChange={(e) => setUnlockPassphrase(e.target.value)}
                      placeholder="输入主口令解锁"
                      autoComplete="current-password"
                      spellCheck={false}
                      autoCapitalize="off"
                      autoCorrect="off"
                      disabled={busy}
                    />
                  </label>
                  <p className="fy-vault-hint">
                    主口令仅用于本机解密，忘记后无法找回。
                  </p>
                  <div className="fy-vault-actions">
                    <Button
                      type="submit"
                      className="fy-control-button-primary"
                      disabled={busy}
                    >
                      解锁加密仓
                    </Button>
                  </div>
                </form>
              </ModelsSection>
            ) : null}

            {status.vault.state === "cooldown" ? (
              <ModelsSection title="解锁暂时冷却中">
                <InlineNotice tone="warning">
                  {status.vault.retryAfterSeconds > 0
                    ? `连续输错主口令次数过多，请等待约 ${formatWaitDuration(status.vault.retryAfterSeconds)} 后点击上方「刷新状态」再重新解锁。`
                    : "冷却时间即将结束，请点击上方「刷新状态」确认是否可重新解锁。"}
                </InlineNotice>
              </ModelsSection>
            ) : null}

            {status.vault.state === "unlocked" ? (
              <ModelsSection title="本次解锁设置与口令">
                <form
                  className="fy-vault-inline-row"
                  noValidate
                  onSubmit={handleSetIdleSubmit}
                >
                  <label
                    className="fy-control-field"
                    htmlFor={`${idPrefix}-idle-minutes`}
                  >
                    空闲自动锁定时长（分钟）
                    <Input
                      ref={idleInputRef}
                      id={`${idPrefix}-idle-minutes`}
                      type="number"
                      min={CREDENTIAL_VAULT_MIN_IDLE_MINUTES}
                      max={CREDENTIAL_VAULT_MAX_IDLE_MINUTES}
                      step={1}
                      inputMode="numeric"
                      value={idleMinutesInput}
                      onChange={(e) => setIdleMinutesInput(e.target.value)}
                      disabled={busy}
                    />
                  </label>
                  <Button type="submit" disabled={busy}>
                    应用空闲时长
                  </Button>
                </form>
                <p className="fy-vault-hint">
                  可配置 1 至 60
                  分钟，仅本次解锁有效；锁屏、休眠或退出应用会立即锁仓，后台调用不会延长倒计时。
                </p>

                {!changeOpen ? (
                  <div className="fy-vault-actions">
                    <Button
                      disabled={busy || status.pendingMigration !== null}
                      onClick={() => {
                        clearAllPassphrases();
                        setChangeRiskAck(false);
                        setChangeOpen(true);
                      }}
                    >
                      修改主口令
                    </Button>
                    {status.pendingMigration !== null ? (
                      <span className="fy-vault-hint">
                        请先完成待续迁移后再修改主口令。
                      </span>
                    ) : null}
                  </div>
                ) : (
                  <form
                    className="fy-vault-form"
                    noValidate
                    onSubmit={handleChangePassphraseSubmit}
                  >
                    <label
                      className="fy-control-field"
                      htmlFor={`${idPrefix}-change-pass`}
                    >
                      新主口令（至少 12 个字符）
                      <SecretInput
                        ref={changePassRef}
                        id={`${idPrefix}-change-pass`}
                        value={changePassphrase}
                        onChange={(e) => setChangePassphrase(e.target.value)}
                        placeholder="输入至少 12 个字符的新主口令"
                        autoComplete="new-password"
                        spellCheck={false}
                        autoCapitalize="off"
                        autoCorrect="off"
                        disabled={busy}
                      />
                    </label>
                    <label
                      className="fy-control-field"
                      htmlFor={`${idPrefix}-change-confirm`}
                    >
                      确认新主口令
                      <SecretInput
                        id={`${idPrefix}-change-confirm`}
                        value={changeConfirm}
                        onChange={(e) => setChangeConfirm(e.target.value)}
                        placeholder="再次输入新主口令"
                        autoComplete="new-password"
                        spellCheck={false}
                        autoCapitalize="off"
                        autoCorrect="off"
                        disabled={busy}
                      />
                    </label>
                    <label className="fy-vault-checkbox-row">
                      <Checkbox
                        checked={changeRiskAck}
                        onCheckedChange={setChangeRiskAck}
                        disabled={busy}
                      />
                      <span>
                        我已知晓：新主口令仅用于本机解密，忘记后无法找回；离线副本仍存在口令猜解风险。
                      </span>
                    </label>
                    <div className="fy-vault-actions">
                      <Button
                        type="submit"
                        className="fy-control-button-primary"
                        disabled={busy || status.pendingMigration !== null}
                      >
                        更新主口令
                      </Button>
                      <Button
                        type="button"
                        disabled={busy}
                        onClick={() => {
                          clearAllPassphrases();
                          setChangeRiskAck(false);
                          setChangeOpen(false);
                        }}
                      >
                        取消
                      </Button>
                    </div>
                  </form>
                )}
              </ModelsSection>
            ) : null}

            <ModelsSection title="已绑定连接">
              {status.connections.length === 0 ? (
                <p className="fy-vault-hint">
                  当前还没有绑定到凭据存储的模型连接。
                </p>
              ) : (
                <ul className="fy-model-health-list fy-vault-connection-list">
                  {status.connections.map((conn) => {
                    const storageMeta = STORAGE_LABELS[conn.storage];
                    const isPendingTarget =
                      status.pendingMigration?.providerId === conn.providerId;
                    const blockedByOtherPending =
                      status.pendingMigration !== null && !isPendingTarget;
                    const canShowMigrate =
                      status.native === "ready" && conn.canMigrate;
                    const isConfirmingThis =
                      confirmingMigrationTarget?.kind === "connection" &&
                      confirmingMigrationTarget.providerId === conn.providerId;
                    const displayName =
                      conn.name.trim().length > 0 ? conn.name : conn.providerId;

                    return (
                      <li key={conn.providerId} className="fy-model-health-row">
                        <div className="fy-model-health-main">
                          <div className="fy-model-health-title">
                            <strong>{displayName}</strong>
                            <Badge tone={storageMeta.tone}>
                              {storageMeta.label}
                            </Badge>
                          </div>
                          {conn.name.trim().length > 0 &&
                          conn.name !== conn.providerId ? (
                            <p className="fy-model-health-meta">
                              {conn.providerId}
                            </p>
                          ) : null}
                          {canShowMigrate && blockedByOtherPending ? (
                            <p className="fy-model-health-meta">
                              请先完成上方待续迁移，再迁回此连接。
                            </p>
                          ) : canShowMigrate && isPendingTarget ? (
                            <p className="fy-model-health-meta">
                              该连接存在待续迁移，请在上方区域继续完成。
                            </p>
                          ) : canShowMigrate &&
                            status.vault.state !== "unlocked" ? (
                            <p className="fy-model-health-meta">
                              请先解锁本地加密仓后再迁回系统钥匙串。
                            </p>
                          ) : null}
                        </div>

                        {canShowMigrate && !isPendingTarget ? (
                          <div className="fy-model-health-actions">
                            {!isConfirmingThis ? (
                              <Button
                                disabled={
                                  busy ||
                                  blockedByOtherPending ||
                                  status.vault.state !== "unlocked"
                                }
                                onClick={() =>
                                  setConfirmingMigrationTarget({
                                    kind: "connection",
                                    providerId: conn.providerId,
                                  })
                                }
                              >
                                迁回系统钥匙串
                              </Button>
                            ) : null}
                          </div>
                        ) : null}

                        {canShowMigrate && isConfirmingThis ? (
                          <div className="fy-vault-inline-confirm">
                            <p>
                              确认将「{displayName}
                              」的受管凭据迁回系统钥匙串？仅迁移这一条连接，不会自动搬迁其他连接。
                            </p>
                            <div className="fy-vault-actions">
                              <Button
                                className="fy-control-button-primary"
                                disabled={busy}
                                onClick={() =>
                                  handleConfirmMigrateConnection(
                                    conn.providerId,
                                  )
                                }
                              >
                                确认迁回
                              </Button>
                              <Button
                                disabled={busy}
                                onClick={() =>
                                  setConfirmingMigrationTarget(null)
                                }
                              >
                                取消
                              </Button>
                            </div>
                          </div>
                        ) : null}
                      </li>
                    );
                  })}
                </ul>
              )}
            </ModelsSection>

            {status.vault.state !== "absent" ? (
              <ModelsSection title="忘记主口令与重置">
                {activeReset ? (
                  <div
                    className="fy-vault-reset-review"
                    data-testid="credential-vault-reset-review"
                  >
                    <h4>确认重置本地加密仓</h4>
                    <InlineNotice tone="warning">
                      重置本地加密仓只会销毁本机旧加密仓并使旧凭据引用失效，不会在模型服务商处撤销你的
                      API Key。如需停用旧密钥，请另行前往对应服务商控制台撤销。
                    </InlineNotice>
                    <ul className="fy-vault-impact-list">
                      <li>
                        受影响连接（{activeReset.providerIds.length} 个）：
                        {activeReset.providerIds.length === 0
                          ? "无"
                          : activeReset.providerIds
                              .map((pid) => connectionDisplayName(status, pid))
                              .join("、")}
                      </li>
                      <li>受影响自定义敏感请求头：{activeReset.headers} 项</li>
                      <li>未匹配记录：{activeReset.unmatched} 条</li>
                      <li>
                        重置后无法通过旧备份或旧数据库恢复已作废的凭据引用。
                      </li>
                    </ul>

                    {status.vault.revision !== activeReset.expectedRevision ? (
                      <div className="fy-vault-actions">
                        <p className="fy-vault-hint">
                          凭据仓状态已更新，当前重置清单已过期，请重新准备重置。
                        </p>
                        <Button
                          className="fy-control-button-danger"
                          disabled={busy}
                          onClick={handlePrepareReset}
                        >
                          重新准备重置
                        </Button>
                      </div>
                    ) : (
                      <>
                        <label className="fy-vault-checkbox-row">
                          <Checkbox
                            checked={resetAck}
                            onCheckedChange={setResetAck}
                            disabled={busy}
                          />
                          <span>
                            我已核对全部受影响范围，并知晓本地重置不会在服务商处撤销
                            API Key
                          </span>
                        </label>
                        <div className="fy-vault-actions">
                          <Button
                            className="fy-control-button-danger"
                            disabled={busy || !resetAck}
                            onClick={handleConfirmReset}
                          >
                            确认永久重置
                          </Button>
                          <Button
                            disabled={busy}
                            onClick={() => {
                              setResetAck(false);
                              setDismissedResetId(activeReset.confirmationId);
                            }}
                          >
                            取消
                          </Button>
                        </div>
                      </>
                    )}
                  </div>
                ) : (
                  <>
                    <p className="fy-vault-hint">
                      如果忘记主口令，请先准备重置以列出全部受影响连接、自定义敏感请求头和未匹配记录，核对后再二次确认。
                    </p>
                    <div className="fy-vault-actions">
                      <Button
                        className="fy-control-button-danger"
                        disabled={busy}
                        onClick={handlePrepareReset}
                      >
                        忘记口令并准备重置
                      </Button>
                    </div>
                  </>
                )}
              </ModelsSection>
            ) : null}
          </>
        )}
      </div>
    </Dialog>
  );
}
