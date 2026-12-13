import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type Dispatch,
  type MutableRefObject,
  type SetStateAction,
} from "react";

import {
  isToolOnlyApi,
  providerApiCredentialError,
  type ApiProtocol,
} from "../../domain/configuration/providerApi";
import type {
  ChangePlanErrorCode,
  CredentialStorageIntent,
} from "../../shared/features/change-plans";
import type { CredentialChangePlanErrorCode } from "../../shared/features/change-plans-ui/changePlanErrors";
import type { VaultRecoveryAction } from "../../shared/features/controls/VaultRecovery";
import {
  CredentialVaultPortError,
  classifyCredentialVaultError,
  createCredentialVaultOperationId,
  credentialVaultErrorNotice,
  type CredentialVaultPort,
  type CredentialVaultStatus,
} from "../../shared/features/credential-vault";
import type { ProviderAppId } from "../../shared/features/types";
import type { Notice } from "./feedback";
import {
  QUICK_SETUP_PROVIDER_IDS,
  buildQuickSetupRequest,
  invalidBaseUrlMessage,
  isHttpUrl,
  validateQuickSetup,
  type QuickSetupErrors,
} from "./quickSetup";

type TrialOwner = {
  readonly operationId: string;
  readonly trialRevision: string;
  readonly port: CredentialVaultPort;
};

export type CodexVaultChoice =
  | { readonly kind: "localVault"; readonly revision: number }
  | { readonly kind: "sessionOnly" };

export interface UseCodexCredentialVaultOptions {
  readonly app: ProviderAppId;
  readonly active: boolean;
  readonly undoEpoch: number;
  readonly providerId: string;
  readonly providerExists: boolean;
  readonly summaryReady: boolean;
  readonly credentialVaultPort: CredentialVaultPort;
  readonly baseUrl: string;
  readonly baseUrlRef: Readonly<MutableRefObject<string>>;
  readonly apiKey: string;
  readonly apiKeyRef: Readonly<MutableRefObject<string>>;
  readonly protocol: ApiProtocol;
  readonly name: string;
  readonly modelId: string;
  readonly imageExtension: boolean;
  readonly websockets: boolean;
  readonly restrictedPlan: boolean;
  readonly hasHeaderDraftOrRules: boolean;
  readonly headerLoadReadyForSaveOnly: boolean;
  readonly formBusy: boolean;
  readonly writesBlocked: boolean;
  readonly writeLockRef: MutableRefObject<boolean>;
  readonly captureDraftRevision: () => number;
  readonly isCurrentDraftRevision: (revision: number) => boolean;
  readonly getScopeKey: () => string;
  readonly clearApiKey: () => void;
  readonly setErrors: Dispatch<SetStateAction<QuickSetupErrors>>;
  readonly setNotice: Dispatch<SetStateAction<Notice | null>>;
  readonly setSaveCredentialError: Dispatch<
    SetStateAction<CredentialChangePlanErrorCode | null>
  >;
  readonly focusField: (
    field: "name" | "baseUrl" | "apiKey" | "modelId",
  ) => void;
}

function hasUrlApiKeyCollision(baseUrl: string, apiKey: string): boolean {
  if (!apiKey || !isHttpUrl(baseUrl)) return false;
  const parsed = new URL(baseUrl);
  const pathCollision = parsed.pathname.split("/").some((segment) => {
    if (segment.includes(apiKey)) return true;
    try {
      return decodeURIComponent(segment).includes(apiKey);
    } catch {
      return false;
    }
  });
  return (
    parsed.hostname.includes(apiKey.toLocaleLowerCase("en-US")) || pathCollision
  );
}

function isSavedLocalCopy(
  status: CredentialVaultStatus,
  operationId: string,
): boolean {
  const expectedProviderId = `local-${operationId}`;
  return status.connections.some(
    (item) =>
      item.providerId === expectedProviderId && item.storage === "localVault",
  );
}

export function useCodexCredentialVault({
  app,
  active,
  undoEpoch,
  providerId,
  providerExists,
  summaryReady,
  credentialVaultPort,
  baseUrl,
  baseUrlRef,
  apiKey,
  apiKeyRef,
  protocol,
  name,
  modelId,
  imageExtension,
  websockets,
  restrictedPlan,
  hasHeaderDraftOrRules,
  headerLoadReadyForSaveOnly,
  formBusy,
  writesBlocked,
  writeLockRef,
  captureDraftRevision,
  isCurrentDraftRevision,
  getScopeKey,
  clearApiKey,
  setErrors,
  setNotice,
  setSaveCredentialError,
  focusField,
}: UseCodexCredentialVaultOptions) {
  const isCodex = app === "codex";
  const [vaultStatus, setVaultStatus] = useState<CredentialVaultStatus | null>(
    null,
  );
  const [vaultChoice, setVaultChoice] = useState<CodexVaultChoice | null>(null);
  const [sessionTrial, setSessionTrial] = useState<{
    readonly baseUrl: string;
    readonly epoch: number;
  } | null>(null);
  const [plaintextConfirmed, setPlaintextConfirmedState] = useState(false);
  const [recoveryDismissed, setRecoveryDismissed] = useState(false);
  const [saveOnlyBusy, setSaveOnlyBusy] = useState(false);
  const [sessionEpoch, setSessionEpoch] = useState(0);

  const mountedRef = useRef(true);
  const activeRef = useRef(active);
  const portRef = useRef(credentialVaultPort);
  const vaultStatusRef = useRef<CredentialVaultStatus | null>(null);
  const opSeqRef = useRef(0);
  const sessionEpochRef = useRef(0);
  const sessionActiveRef = useRef(false);
  const saveOnlyLockRef = useRef(false);
  const providerExistsRef = useRef(providerExists);

  // hasSession describes the whole process. Only this panel's own request
  // can authorize automatic cleanup, including after a lost or late reply.
  const sessionOwnerRef = useRef<TrialOwner | null>(null);
  const releaseTrial = useCallback(async (owner: TrialOwner) => {
    const status = await owner.port.perform({
      kind: "clearSession",
      expectedOperationId: owner.operationId,
    });
    if (sessionOwnerRef.current === owner) sessionOwnerRef.current = null;
    return status;
  }, []);
  // A previous visit's permission must not follow a hidden draft.
  if (!active && plaintextConfirmed) setPlaintextConfirmedState(false);

  useEffect(() => {
    activeRef.current = active;
  }, [active]);

  useEffect(() => {
    portRef.current = credentialVaultPort;
  }, [credentialVaultPort]);

  useEffect(() => {
    providerExistsRef.current = providerExists;
  }, [providerExists]);

  const applyVaultStatus = useCallback(
    (next: CredentialVaultStatus) => {
      vaultStatusRef.current = next;
      setVaultStatus(next);

      const codexConn =
        next.connections.find((item) => item.providerId === providerId) ?? null;
      const localBound = codexConn?.storage === "localVault";
      const nativeBound =
        codexConn?.storage === "native" ||
        codexConn?.storage === "wrapped" ||
        (providerExistsRef.current && !localBound);

      if (next.native === "ready" && !localBound) {
        setVaultChoice(null);
        setPlaintextConfirmedState(false);
        setRecoveryDismissed(false);
        if (sessionActiveRef.current) {
          sessionActiveRef.current = false;
          sessionEpochRef.current += 1;
          setSessionEpoch(sessionEpochRef.current);
          setSessionTrial(null);
        }
        return;
      }

      if (
        sessionActiveRef.current &&
        (!next.hasSession ||
          next.trialRevision !== sessionOwnerRef.current?.trialRevision)
      ) {
        sessionActiveRef.current = false;
        sessionEpochRef.current += 1;
        setSessionEpoch(sessionEpochRef.current);
        setSessionTrial(null);
        setVaultChoice((current) =>
          current?.kind === "sessionOnly" ? null : current,
        );
      }

      setVaultChoice((current) => {
        if (!current) return current;
        if (current.kind === "localVault") {
          const stillAllowed =
            next.vault.state === "unlocked" &&
            (localBound || (next.native === "unavailable" && !nativeBound));
          if (!stillAllowed) {
            setPlaintextConfirmedState(false);
            return null;
          }
          if (current.revision !== next.vault.revision) {
            setPlaintextConfirmedState(false);
            return { kind: "localVault", revision: next.vault.revision };
          }
          return current;
        }
        if (
          !next.hasSession ||
          next.native !== "unavailable" ||
          codexConn !== null ||
          providerExistsRef.current
        ) {
          return null;
        }
        return current;
      });
    },
    [providerId],
  );

  const clearSessionNow = useCallback(
    (options?: {
      readonly notify?: Notice | null;
      readonly reopenRecovery?: boolean;
    }) => {
      const owner = sessionOwnerRef.current;
      sessionEpochRef.current += 1;
      if (mountedRef.current) {
        setSessionEpoch(sessionEpochRef.current);
      }
      sessionActiveRef.current = false;
      if (mountedRef.current) {
        setSessionTrial(null);
        setVaultChoice((current) =>
          current?.kind === "sessionOnly" ? null : current,
        );
        if (options?.reopenRecovery) {
          setRecoveryDismissed(false);
        }
      }
      if (!owner) return;
      const seq = ++opSeqRef.current;
      void releaseTrial(owner).then(
        (next) => {
          if (!mountedRef.current || opSeqRef.current !== seq) return;
          applyVaultStatus(next);
          if (options?.notify) setNotice(options.notify);
        },
        () => {
          if (
            mountedRef.current &&
            activeRef.current &&
            opSeqRef.current === seq
          ) {
            setNotice({
              tone: "warning",
              title: "无法确认临时密钥是否已清除",
              description:
                "本页已停止试用。请锁定加密凭据仓或退出 FyAgent，清除内存中的临时密钥。",
            });
          }
        },
      );
    },
    [applyVaultStatus, releaseTrial, setNotice],
  );

  // Unmount cleanup: invalidate in-flight reads/writes and drop any active or
  // in-flight session-only key in native memory.
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      opSeqRef.current += 1;
      sessionEpochRef.current += 1;
      sessionActiveRef.current = false;
      const owner = sessionOwnerRef.current;
      if (owner) void releaseTrial(owner).catch(() => {});
    };
  }, [releaseTrial]);

  // Leaving the persistent route hides the panel without unmounting it:
  // drop any active or in-flight session-only credential immediately.
  useEffect(() => {
    if (!isCodex || active) return;
    if (sessionOwnerRef.current) {
      clearSessionNow();
    }
  }, [active, clearSessionNow, isCodex]);

  // Load credential vault status ONLY for active Codex panel.
  // Keep state instance-local (no shared cache) and ignore stale/late responses.
  useEffect(() => {
    if (!isCodex || !active) return;
    const seq = ++opSeqRef.current;
    let cancelled = false;
    void credentialVaultPort.status().then(
      (next) => {
        if (cancelled || !mountedRef.current || opSeqRef.current !== seq) {
          return;
        }
        applyVaultStatus(next);
      },
      () => {
        if (cancelled || !mountedRef.current || opSeqRef.current !== seq) {
          return;
        }
        vaultStatusRef.current = null;
        setVaultStatus(null);
        setVaultChoice(null);
        setPlaintextConfirmedState(false);
        setRecoveryDismissed(false);
      },
    );
    return () => {
      cancelled = true;
      opSeqRef.current += 1;
    };
  }, [active, applyVaultStatus, credentialVaultPort, isCodex, undoEpoch]);

  const refreshStatusIfObserved = useCallback(async () => {
    if (!isCodex || vaultStatusRef.current === null) return null;
    const seq = ++opSeqRef.current;
    try {
      const next = await portRef.current.status();
      if (!mountedRef.current || opSeqRef.current !== seq) return null;
      applyVaultStatus(next);
      return next;
    } catch {
      return null;
    }
  }, [applyVaultStatus, isCodex]);

  const existingCodexConnection =
    vaultStatus?.connections.find((item) => item.providerId === providerId) ??
    null;
  const existingLocalVaultBound =
    existingCodexConnection?.storage === "localVault";
  const existingNativeBound =
    existingCodexConnection?.storage === "native" ||
    existingCodexConnection?.storage === "wrapped" ||
    (providerExists && !existingLocalVaultBound);

  const nativeUnavailable =
    isCodex && vaultStatus !== null && vaultStatus.native !== "ready";

  const recoveryNative = vaultStatus?.native ?? "unavailable";
  const recoveryHasExisting = existingNativeBound;
  const recoveryRequiresDisk = existingLocalVaultBound;

  const isSessionActive =
    nativeUnavailable &&
    vaultChoice?.kind === "sessionOnly" &&
    sessionTrial !== null &&
    sessionTrial.baseUrl === baseUrl.trim();

  const isLocalVaultSelected =
    isCodex &&
    vaultStatus !== null &&
    vaultChoice?.kind === "localVault" &&
    vaultStatus.vault.state === "unlocked" &&
    vaultChoice.revision === vaultStatus.vault.revision &&
    (existingLocalVaultBound ||
      (vaultStatus.native === "unavailable" && !existingNativeBound));

  const activeCredentialStorage: CredentialStorageIntent | undefined =
    isLocalVaultSelected && plaintextConfirmed
      ? {
          kind: "localVault",
          revision: vaultChoice.revision,
          plaintextConfirmed: true,
        }
      : undefined;

  // An existing local key stays local when the system keychain recovers.
  // Keeping an unchanged key does not count as rotating it.
  const saveBlockedByVault =
    (nativeUnavailable ||
      (isCodex && existingLocalVaultBound && apiKey.trim().length > 0)) &&
    !activeCredentialStorage;

  const isNewConnection =
    summaryReady && !providerExists && existingCodexConnection === null;

  const canSaveOnly =
    isLocalVaultSelected &&
    isNewConnection &&
    !formBusy &&
    !writesBlocked &&
    !saveOnlyBusy &&
    apiKey.trim().length > 0 &&
    headerLoadReadyForSaveOnly &&
    !hasHeaderDraftOrRules;

  const saveOnlyDisabledReason = !isLocalVaultSelected
    ? null
    : !isNewConnection
      ? "仅新建连接支持只保存到 FyAgent。"
      : !headerLoadReadyForSaveOnly || hasHeaderDraftOrRules
        ? "当前包含自定义请求头，暂不支持仅保存到 FyAgent；清空请求头或勾选允许写入后可保存。"
        : apiKey.trim().length === 0
          ? "请先填写 API Key 后再仅保存到 FyAgent。"
          : formBusy || writesBlocked || saveOnlyBusy
            ? "当前有操作正在进行，请稍候。"
            : null;

  const setPlaintextConfirmed = useCallback((checked: boolean) => {
    setPlaintextConfirmedState(checked === true);
  }, []);

  const clearPlaintextConfirmation = useCallback(() => {
    setPlaintextConfirmedState(false);
  }, []);

  const onSensitiveDraftChange = useCallback(
    (kind: "baseUrl" | "apiKey" | "protocol" | "headers" | "fill") => {
      setPlaintextConfirmedState(false);
      if (kind === "baseUrl" || kind === "apiKey" || kind === "fill") {
        if (sessionOwnerRef.current) {
          clearSessionNow({
            notify:
              kind === "baseUrl"
                ? {
                    tone: "info",
                    title: "临时试用已结束",
                    description:
                      "服务地址已更改，临时密钥已从内存中清除。如需继续试用，请重新输入 API Key 并开启临时试用。",
                  }
                : null,
            reopenRecovery: false,
          });
        }
      }
    },
    [clearSessionNow],
  );

  const handleCancelRecovery = useCallback(() => {
    if (sessionOwnerRef.current) {
      clearSessionNow();
    }
    setVaultChoice(null);
    setPlaintextConfirmedState(false);
    setRecoveryDismissed(true);
  }, [clearSessionNow]);

  const handleReopenRecovery = useCallback(() => {
    if (sessionOwnerRef.current) {
      clearSessionNow();
    }
    setVaultChoice(null);
    setPlaintextConfirmedState(false);
    setRecoveryDismissed(false);
  }, [clearSessionNow]);

  const handleEndSession = useCallback(() => {
    clearSessionNow({
      notify: {
        tone: "info",
        title: "临时试用已结束",
        description:
          "已清除进程内存中的临时密钥。如需继续试用或保存，请重新填写 API Key。",
      },
      reopenRecovery: true,
    });
  }, [clearSessionNow]);

  const handleRecoveryAction = useCallback(
    async (action: VaultRecoveryAction): Promise<void> => {
      if (!isCodex) return;

      if (action.kind === "retryNative") {
        const seq = ++opSeqRef.current;
        const next = await portRef.current.status();
        if (!mountedRef.current || opSeqRef.current !== seq) return;
        applyVaultStatus(next);
        return;
      }

      if (action.kind === "create") {
        const seq = ++opSeqRef.current;
        const operationId = createCredentialVaultOperationId();
        try {
          const next = await portRef.current.perform({
            kind: "create",
            operationId,
            revision: action.revision,
            passphrase: action.passphrase,
            riskAcknowledged: true,
          });
          if (!mountedRef.current || opSeqRef.current !== seq) return;
          applyVaultStatus(next);
          if (next.vault.state === "absent") {
            throw new CredentialVaultPortError("unknown");
          }
        } catch (cause) {
          if (
            mountedRef.current &&
            opSeqRef.current === seq &&
            classifyCredentialVaultError(cause) !== "native_only"
          ) {
            try {
              const refreshed = await portRef.current.status();
              if (mountedRef.current && opSeqRef.current === seq) {
                applyVaultStatus(refreshed);
              }
            } catch {
              // Keep the primary failure visible.
            }
          }
          throw cause;
        }
        return;
      }

      if (action.kind === "unlock") {
        const seq = ++opSeqRef.current;
        try {
          const next = await portRef.current.perform({
            kind: "unlock",
            passphrase: action.passphrase,
          });
          if (!mountedRef.current || opSeqRef.current !== seq) return;
          applyVaultStatus(next);
          if (next.vault.state !== "unlocked") {
            throw new CredentialVaultPortError("locked");
          }
        } catch (cause) {
          if (
            mountedRef.current &&
            opSeqRef.current === seq &&
            classifyCredentialVaultError(cause) !== "native_only"
          ) {
            try {
              const refreshed = await portRef.current.status();
              if (mountedRef.current && opSeqRef.current === seq) {
                applyVaultStatus(refreshed);
              }
            } catch {
              // Keep the primary failure visible.
            }
          }
          throw cause;
        }
        return;
      }

      if (action.kind === "localVault") {
        const current = vaultStatusRef.current;
        const conn =
          current?.connections.find((item) => item.providerId === providerId) ??
          null;
        const localBound = conn?.storage === "localVault";
        const nativeBound =
          conn?.storage === "native" ||
          conn?.storage === "wrapped" ||
          (providerExistsRef.current && !localBound);
        const allowed =
          current !== null &&
          current.vault.state === "unlocked" &&
          current.vault.revision === action.revision &&
          (localBound || (current.native === "unavailable" && !nativeBound));
        if (!allowed) {
          await refreshStatusIfObserved();
          throw new CredentialVaultPortError("stale");
        }
        if (sessionOwnerRef.current) {
          clearSessionNow();
        }
        setVaultChoice({ kind: "localVault", revision: action.revision });
        setPlaintextConfirmedState(false);
        setRecoveryDismissed(false);
        setNotice(null);
        setSaveCredentialError(null);
        return;
      }

      // action.kind === "sessionOnly"
      const current = vaultStatusRef.current;
      const hasBoundConnection =
        providerExistsRef.current ||
        Boolean(
          current?.connections.some((item) => item.providerId === providerId),
        );
      if (!current || current.native !== "unavailable" || hasBoundConnection) {
        await refreshStatusIfObserved();
        throw new CredentialVaultPortError("stale");
      }

      // A missing revision can be refreshed for the next explicit click only.
      // Never substitute a revision obtained after this user action.
      if (!current.trialRevision) {
        const refreshed = await refreshStatusIfObserved();
        if (!mountedRef.current || !activeRef.current) return;
        throw new CredentialVaultPortError(
          refreshed?.trialRevision ? "stale" : "unknown",
        );
      }
      const trimmedUrl = baseUrlRef.current.trim();
      const trimmedKey = apiKeyRef.current.trim();
      if (!isHttpUrl(trimmedUrl)) {
        setErrors((cur) => ({
          ...cur,
          baseUrl: invalidBaseUrlMessage("codex"),
        }));
        focusField("baseUrl");
        return;
      }
      if (/[\r\n\0]/u.test(trimmedUrl)) {
        setErrors((cur) => ({
          ...cur,
          baseUrl: "服务地址包含不支持的控制字符",
        }));
        focusField("baseUrl");
        return;
      }
      if (!trimmedKey) {
        setErrors((cur) => ({ ...cur, apiKey: "请输入 API Key" }));
        focusField("apiKey");
        return;
      }
      if (/[\r\n\0]/u.test(trimmedKey)) {
        setErrors((cur) => ({
          ...cur,
          apiKey: "API Key 包含不支持的控制字符",
        }));
        focusField("apiKey");
        return;
      }
      if (restrictedPlan || isToolOnlyApi(trimmedUrl, trimmedKey)) {
        setErrors((cur) => ({
          ...cur,
          apiKey: "此套餐仅限在允许的目标编程工具中使用，无法开启临时试用。",
        }));
        focusField("apiKey");
        return;
      }
      const credErr = providerApiCredentialError(
        trimmedUrl,
        trimmedKey,
        protocol,
      );
      if (credErr) {
        setErrors((cur) => ({ ...cur, apiKey: credErr }));
        focusField("apiKey");
        return;
      }
      if (QUICK_SETUP_PROVIDER_IDS.codex.includes(trimmedKey)) {
        setErrors((cur) => ({ ...cur, apiKey: "API Key 不能使用该值" }));
        focusField("apiKey");
        return;
      }
      if (hasUrlApiKeyCollision(trimmedUrl, trimmedKey)) {
        setErrors((cur) => ({ ...cur, baseUrl: "服务地址不能包含 API Key" }));
        focusField("baseUrl");
        return;
      }

      setErrors((cur) => ({
        ...cur,
        baseUrl: undefined,
        apiKey: undefined,
      }));
      setNotice(null);
      setSaveCredentialError(null);

      const seq = ++opSeqRef.current;
      const epoch = ++sessionEpochRef.current;
      setSessionEpoch(epoch);
      const capturedScope = getScopeKey();
      const owner = {
        operationId: createCredentialVaultOperationId(),
        trialRevision: current.trialRevision,
        port: portRef.current,
      };
      sessionOwnerRef.current = owner;
      try {
        const next = await owner.port.perform({
          kind: "sessionOnly",
          operationId: owner.operationId,
          expectedTrialRevision: owner.trialRevision,
          baseUrl: trimmedUrl,
          apiKey: trimmedKey,
        });
        const stale =
          !mountedRef.current ||
          !activeRef.current ||
          opSeqRef.current !== seq ||
          sessionEpochRef.current !== epoch ||
          getScopeKey() !== capturedScope ||
          baseUrlRef.current.trim() !== trimmedUrl ||
          apiKeyRef.current.trim() !== trimmedKey;
        if (stale) {
          void releaseTrial(owner).catch(() => {});
          return;
        }
        if (next.trialRevision !== owner.trialRevision)
          throw new CredentialVaultPortError("stale");
        applyVaultStatus(next);
        if (!next.hasSession) {
          throw new CredentialVaultPortError("unknown");
        }
        sessionActiveRef.current = true;
        clearApiKey();
        setSessionTrial({ baseUrl: trimmedUrl, epoch });
        setVaultChoice({ kind: "sessionOnly" });
        setPlaintextConfirmedState(false);
        setRecoveryDismissed(false);
      } catch (cause) {
        // A rejected IPC response does not tell us whether the trial began.
        // Clear only this operation. Keep its identity until cleanup succeeds
        // so leaving the page can retry a failed cleanup.
        const refreshed = await releaseTrial(owner).catch(() => null);
        if (!mountedRef.current || opSeqRef.current !== seq) return;
        if (refreshed) applyVaultStatus(refreshed);
        else if (classifyCredentialVaultError(cause) !== "native_only") {
          await refreshStatusIfObserved();
        }
        throw cause;
      }
    },
    [
      apiKeyRef,
      applyVaultStatus,
      baseUrlRef,
      clearApiKey,
      clearSessionNow,
      focusField,
      getScopeKey,
      isCodex,
      protocol,
      providerId,
      refreshStatusIfObserved,
      releaseTrial,
      restrictedPlan,
      setErrors,
      setNotice,
      setSaveCredentialError,
    ],
  );

  const handleSaveOnly = useCallback(async () => {
    if (
      !isCodex ||
      !canSaveOnly ||
      saveOnlyLockRef.current ||
      writeLockRef.current ||
      !vaultChoice ||
      vaultChoice.kind !== "localVault"
    ) {
      return;
    }

    const validated = validateQuickSetup(
      {
        name,
        baseUrl,
        apiKey: apiKeyRef.current,
        modelId,
        protocol,
      },
      "codex",
      false,
    );
    if (!validated.ok) {
      setErrors(validated.errors);
      const firstInvalid = (
        ["name", "baseUrl", "apiKey", "modelId"] as const
      ).find((field) => validated.errors[field]);
      if (firstInvalid) focusField(firstInvalid);
      return;
    }

    setErrors({});
    setSaveCredentialError(null);
    setNotice(null);

    const request = buildQuickSetupRequest("codex", validated.value, {
      imageExtension,
      websockets,
    });
    const operationId = createCredentialVaultOperationId();
    const expectedRevision = vaultChoice.revision;
    const draftRevision = captureDraftRevision();
    const capturedScope = getScopeKey();
    const seq = ++opSeqRef.current;

    saveOnlyLockRef.current = true;
    writeLockRef.current = true;
    setSaveOnlyBusy(true);

    const finishConfirmedSave = (confirmedStatus: CredentialVaultStatus) => {
      applyVaultStatus(confirmedStatus);
      setPlaintextConfirmedState(false);
      if (
        getScopeKey() === capturedScope &&
        isCurrentDraftRevision(draftRevision)
      ) {
        clearApiKey();
      }
      setNotice({
        tone: "info",
        title: "已保存到 FyAgent，未更改 Codex",
        description:
          "密钥已保存在本地加密仓，其余草稿已保留，Codex 配置文件未改动。",
      });
    };

    try {
      const next = await portRef.current.perform({
        kind: "saveOnly",
        operationId,
        revision: expectedRevision,
        request,
      });
      if (!mountedRef.current || opSeqRef.current !== seq) return;
      if (isSavedLocalCopy(next, operationId)) {
        finishConfirmedSave(next);
        return;
      }
      applyVaultStatus(next);
      // Returned snapshot did not list the new connection yet: verify once via
      // status() without resending saveOnly.
      try {
        const verified = await portRef.current.status();
        if (!mountedRef.current || opSeqRef.current !== seq) return;
        if (isSavedLocalCopy(verified, operationId)) {
          finishConfirmedSave(verified);
          return;
        }
        applyVaultStatus(verified);
      } catch {
        if (!mountedRef.current || opSeqRef.current !== seq) return;
      }
      setNotice({
        tone: "warning",
        title: "无法确认是否已保存到 FyAgent",
        description:
          "未更改 Codex 配置，已保留当前草稿和 API Key。请打开加密凭据仓核对连接列表后再决定是否重试。",
      });
    } catch (cause) {
      if (!mountedRef.current || opSeqRef.current !== seq) return;
      const code = classifyCredentialVaultError(cause);
      // Never blindly resend saveOnly on exception; read back status() once to
      // determine whether the write actually landed.
      if (code !== "native_only") {
        try {
          const reread = await portRef.current.status();
          if (!mountedRef.current || opSeqRef.current !== seq) return;
          if (isSavedLocalCopy(reread, operationId)) {
            finishConfirmedSave(reread);
            return;
          }
          applyVaultStatus(reread);
          const copy = credentialVaultErrorNotice(code);
          setNotice({
            tone: "error",
            title: copy.title,
            description: `${copy.description} 当前草稿和 API Key 已保留，未更改 Codex。`,
          });
          return;
        } catch {
          if (!mountedRef.current || opSeqRef.current !== seq) return;
          setNotice({
            tone: "warning",
            title: "无法确认是否已保存到 FyAgent",
            description:
              "未更改 Codex 配置，已保留当前草稿和 API Key。请刷新状态或打开加密凭据仓核对后再决定是否重试。",
          });
          return;
        }
      }
      const copy = credentialVaultErrorNotice(code);
      setNotice({
        tone: "error",
        title: copy.title,
        description: copy.description,
      });
    } finally {
      saveOnlyLockRef.current = false;
      writeLockRef.current = false;
      if (mountedRef.current) {
        setSaveOnlyBusy(false);
      }
    }
  }, [
    apiKeyRef,
    applyVaultStatus,
    baseUrl,
    canSaveOnly,
    captureDraftRevision,
    clearApiKey,
    focusField,
    getScopeKey,
    imageExtension,
    isCodex,
    isCurrentDraftRevision,
    modelId,
    name,
    protocol,
    setErrors,
    setNotice,
    setSaveCredentialError,
    vaultChoice,
    websockets,
    writeLockRef,
  ]);

  const handleSessionFetchFailure = useCallback(async () => {
    if (!sessionActiveRef.current) return false;
    const refreshed = await refreshStatusIfObserved();
    if (refreshed && !refreshed.hasSession) {
      setNotice({
        tone: "warning",
        title: "临时试用密钥已清除或失效",
        description:
          "请重新填写 API Key 并开启临时试用，或改用其他密钥保存方式。",
      });
      return true;
    }
    return false;
  }, [refreshStatusIfObserved, setNotice]);

  const handlePlanCredentialFailure = useCallback(
    (code?: ChangePlanErrorCode) => {
      if (!isCodex || vaultStatusRef.current === null) return;
      if (
        code === "credential_read_failed" ||
        code === "secret_dependency_unavailable" ||
        code === "stale" ||
        code === "invalid_configuration"
      ) {
        void refreshStatusIfObserved();
      }
    },
    [isCodex, refreshStatusIfObserved],
  );

  return {
    vaultStatus,
    nativeUnavailable,
    recoveryDismissed,
    recoveryNative,
    recoveryHasExisting,
    recoveryRequiresDisk,
    isSessionActive,
    isLocalVaultSelected,
    plaintextConfirmed,
    activeCredentialStorage,
    saveBlockedByVault,
    canSaveOnly,
    saveOnlyBusy,
    saveOnlyDisabledReason,
    sessionEpoch,
    sessionEpochRef,
    setPlaintextConfirmed,
    clearPlaintextConfirmation,
    onSensitiveDraftChange,
    handleRecoveryAction,
    handleCancelRecovery,
    handleReopenRecovery,
    handleEndSession,
    handleSaveOnly,
    handleSessionFetchFailure,
    handlePlanCredentialFailure,
    refreshStatusIfObserved,
  };
}
