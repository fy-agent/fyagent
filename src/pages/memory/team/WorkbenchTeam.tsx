import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type FormEvent,
  type KeyboardEvent,
} from "react";

import {
  isTeamScope,
  normalizeTeamFingerprint,
  parseTeam,
  parseTeamPreview,
  type Team,
  type TeamBan,
  type TeamPreview,
  type WorkbenchTeamPort,
} from "../../../shared/features/workbench-team";
import { Button } from "../../../shared/ui/Button";
import { Checkbox } from "../../../shared/ui/Checkbox";
import { usePersistentVisibility } from "../../../shared/ui/PersistentSurface";
import {
  Badge,
  EmptyState,
  InlineNotice,
  Input,
  Spinner,
} from "../../../shared/ui/primitives";
import {
  TEAM_DRIFT_MESSAGE,
  TEAM_STATE_META,
  describeTeamError,
  diffTeamBans,
  diffTeamRules,
  formatTeamBan,
  formatTeamTimestamp,
  teamBanKey,
} from "./helpers";
import "./workbench-team.css";

function expireTeam(team: Team | null): Team | null {
  if (
    team?.state !== "active" ||
    !team.expiresAtMs ||
    Date.now() < team.expiresAtMs
  )
    return team;
  return { ...team, state: "expired", rules: [], bans: [] };
}

export interface WorkbenchTeamProps {
  readonly scope: string;
  readonly active: boolean;
  readonly port: WorkbenchTeamPort;
}

type BusyOp = "read" | "preview" | "accept" | "revoke";
type Notice = {
  readonly tone: "info" | "warning" | "error";
  readonly text: string;
};

const REQUEST_TIMEOUT_MS = 60_000;

function BanList({ bans }: { readonly bans: readonly TeamBan[] }) {
  if (bans.length === 0) {
    return <p className="fy-wt-muted">当前未设置额外禁用项。</p>;
  }
  return (
    <ul className="fy-wt-list">
      {bans.map((ban) => {
        const display = formatTeamBan(ban);
        return (
          <li key={teamBanKey(ban)} className="fy-wt-item">
            <Badge tone="warning">{display.badge}</Badge>
            <span className="fy-wt-item-text">{display.summary}</span>
          </li>
        );
      })}
    </ul>
  );
}

function WorkbenchTeamWorkspace({
  scope,
  visible,
  port,
}: {
  readonly scope: string;
  readonly visible: boolean;
  readonly port: WorkbenchTeamPort;
}) {
  const fpInputId = useId();
  const fpHintId = useId();
  const fpErrorId = useId();

  const requestEpochRef = useRef(0);
  const inFlightOpRef = useRef<BusyOp | null>(null);
  const pickTriggerRef = useRef<HTMLButtonElement>(null);
  const revokeTriggerRef = useRef<HTMLButtonElement>(null);
  const previewCancelRef = useRef<HTMLButtonElement>(null);
  const revokeCancelRef = useRef<HTMLButtonElement>(null);
  const pendingFocusRef = useRef<"pick" | "revoke" | null>(null);
  const hasReviewOpenRef = useRef(false);

  const [team, setTeam] = useState<Team | null>(null);
  const [busyOp, setBusyOp] = useState<BusyOp | null>(null);
  const [busyLabel, setBusyLabel] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [notice, setNotice] = useState<Notice | null>(null);
  const [verificationRequired, setVerificationRequired] = useState(false);

  const [preview, setPreview] = useState<TeamPreview | null>(null);
  const [fingerprintDraft, setFingerprintDraft] = useState("");
  const [fingerprintError, setFingerprintError] = useState<string | null>(null);

  const [revokeOpen, setRevokeOpen] = useState(false);
  const [revokeConsent, setRevokeConsent] = useState(false);

  const [prevVisible, setPrevVisible] = useState(visible);
  if (prevVisible !== visible) {
    setPrevVisible(visible);
    if (!visible) {
      setPreview(null);
      setFingerprintDraft("");
      setFingerprintError(null);
      setRevokeOpen(false);
      setRevokeConsent(false);
      setBusyOp(null);
      setBusyLabel(null);
    }
  }

  useEffect(() => {
    hasReviewOpenRef.current = preview !== null || revokeOpen;
  }, [preview, revokeOpen]);

  const closePreview = useCallback((restoreFocus: boolean) => {
    if (restoreFocus) {
      pendingFocusRef.current = "pick";
    }
    setPreview(null);
    setFingerprintDraft("");
    setFingerprintError(null);
  }, []);

  const closeRevoke = useCallback((restoreFocus: boolean) => {
    if (restoreFocus) {
      pendingFocusRef.current = "revoke";
    }
    setRevokeOpen(false);
    setRevokeConsent(false);
  }, []);

  const runRead = useCallback(
    async (manualRefresh: boolean) => {
      if (inFlightOpRef.current !== null) return;
      const epoch = requestEpochRef.current + 1;
      requestEpochRef.current = epoch;
      inFlightOpRef.current = "read";
      setBusyOp("read");
      setBusyLabel("正在读取本机团队状态…");
      setLoadError(null);
      if (manualRefresh) {
        setNotice(null);
      }

      let timedOut = false;
      const timer = window.setTimeout(() => {
        if (requestEpochRef.current !== epoch) return;
        timedOut = true;
        requestEpochRef.current += 1;
        inFlightOpRef.current = null;
        setBusyOp(null);
        setBusyLabel(null);
        setLoadError("读取本机团队状态超时，请点击「刷新状态」重试。");
      }, REQUEST_TIMEOUT_MS);

      try {
        const raw = await port.read(scope);
        if (requestEpochRef.current !== epoch || timedOut) return;
        const parsed = expireTeam(parseTeam(raw, scope));
        if (!parsed) {
          const msg =
            "返回的数据与当前项目不匹配或不完整，已拦截显示，请点击「刷新状态」重新核实。";
          setLoadError(msg);
          setNotice({ tone: "error", text: msg });
          return;
        }
        setTeam(parsed);
        setVerificationRequired(false);
        setLoadError(null);
        setPreview(null);
        setFingerprintDraft("");
        setFingerprintError(null);
        setRevokeOpen(false);
        setRevokeConsent(false);
        if (manualRefresh) {
          setNotice({ tone: "info", text: "已刷新本机团队状态。" });
        }
      } catch (error) {
        if (requestEpochRef.current !== epoch || timedOut) return;
        const described = describeTeamError(error, "read");
        setLoadError(described.message);
        setNotice({ tone: "error", text: described.message });
      } finally {
        window.clearTimeout(timer);
        if (requestEpochRef.current === epoch && !timedOut) {
          inFlightOpRef.current = null;
          setBusyOp(null);
          setBusyLabel(null);
        }
      }
    },
    [port, scope],
  );

  useEffect(() => {
    if (!visible) {
      requestEpochRef.current += 1;
      inFlightOpRef.current = null;
      return;
    }
    const timer = window.setTimeout(() => {
      void runRead(false);
    }, 0);
    return () => {
      window.clearTimeout(timer);
      requestEpochRef.current += 1;
      inFlightOpRef.current = null;
    };
  }, [visible, runRead]);

  // Revoke any open preview token or armed revoke confirmation when window blurs or hides.
  // Keep in-flight native file picker (`preview`) alive because OS file dialogs blur the app window.
  useEffect(() => {
    if (!visible) return;
    const cancelPendingReview = () => {
      if (inFlightOpRef.current === "preview" || !hasReviewOpenRef.current) {
        return;
      }
      setPreview(null);
      setFingerprintDraft("");
      setFingerprintError(null);
      setRevokeOpen(false);
      setRevokeConsent(false);
      setNotice({
        tone: "warning",
        text: "窗口切换后已取消待核对操作，请重新选择规范包或重新确认。",
      });
    };
    const handleVisibility = () => {
      if (document.visibilityState === "hidden") {
        cancelPendingReview();
      }
    };
    window.addEventListener("blur", cancelPendingReview);
    document.addEventListener("visibilitychange", handleVisibility);
    return () => {
      window.removeEventListener("blur", cancelPendingReview);
      document.removeEventListener("visibilitychange", handleVisibility);
    };
  }, [visible]);

  useEffect(() => {
    if (preview) {
      previewCancelRef.current?.focus();
    }
  }, [preview]);

  useEffect(() => {
    if (revokeOpen) {
      revokeCancelRef.current?.focus();
    }
  }, [revokeOpen]);

  useEffect(() => {
    if (preview !== null || revokeOpen || pendingFocusRef.current === null) {
      return;
    }
    const target = pendingFocusRef.current;
    pendingFocusRef.current = null;
    if (target === "pick") {
      pickTriggerRef.current?.focus();
    } else {
      revokeTriggerRef.current?.focus();
    }
  }, [preview, revokeOpen]);

  const handlePreview = useCallback(async () => {
    if (inFlightOpRef.current !== null || verificationRequired) return;
    const epoch = requestEpochRef.current + 1;
    requestEpochRef.current = epoch;
    inFlightOpRef.current = "preview";
    setBusyOp("preview");
    setBusyLabel("正在选择并解析团队规范包…");
    setNotice(null);
    setRevokeOpen(false);
    setRevokeConsent(false);

    let timedOut = false;
    const timer = window.setTimeout(() => {
      if (requestEpochRef.current !== epoch) return;
      timedOut = true;
      requestEpochRef.current += 1;
      inFlightOpRef.current = null;
      setBusyOp(null);
      setBusyLabel(null);
      setNotice({ tone: "error", text: "选择规范包超时，请重试。" });
    }, REQUEST_TIMEOUT_MS);

    try {
      const raw = await port.preview(scope);
      if (requestEpochRef.current !== epoch || timedOut) return;
      if (raw === null) {
        return;
      }
      const parsed = parseTeamPreview(raw, scope);
      if (!parsed) {
        setNotice({
          tone: "error",
          text: "规范包预览数据异常或不属于当前项目，已拦截显示，请重新选择。",
        });
        return;
      }
      setPreview(parsed);
      setFingerprintDraft("");
      setFingerprintError(null);
    } catch (error) {
      if (requestEpochRef.current !== epoch || timedOut) return;
      const described = describeTeamError(error, "preview");
      setNotice({ tone: "error", text: described.message });
    } finally {
      window.clearTimeout(timer);
      if (requestEpochRef.current === epoch && !timedOut) {
        inFlightOpRef.current = null;
        setBusyOp(null);
        setBusyLabel(null);
      }
    }
  }, [port, scope, verificationRequired]);

  useEffect(() => {
    if (!visible || team?.state !== "active" || !team.expiresAtMs) return;
    const expiry = team.expiresAtMs;
    let timer: number;
    const update = () => {
      window.clearTimeout(timer);
      const remaining = expiry - Date.now();
      if (remaining > 0) {
        timer = window.setTimeout(update, Math.min(remaining, 2_147_483_647));
        return;
      }
      setTeam(expireTeam);
      setPreview(null);
      setFingerprintDraft("");
      setNotice(null);
    };
    timer = window.setTimeout(update, 0);
    window.addEventListener("focus", update);
    document.addEventListener("visibilitychange", update);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("focus", update);
      document.removeEventListener("visibilitychange", update);
    };
  }, [visible, team]);

  const subsequentFingerprintConflict = useMemo(() => {
    if (!preview || preview.firstTrust) return false;
    return (
      team !== null &&
      team.fingerprint !== null &&
      team.fingerprint !== preview.proposed.fingerprint
    );
  }, [preview, team]);

  const handleAcceptSubmit = useCallback(
    async (event: FormEvent<HTMLFormElement>) => {
      event.preventDefault();
      if (!preview || inFlightOpRef.current !== null || verificationRequired) {
        return;
      }
      if (subsequentFingerprintConflict) {
        setNotice({
          tone: "error",
          text: "规范包公钥指纹与本机已绑定组织不一致，已阻止应用，请先刷新核实或主动撤权。",
        });
        return;
      }

      const expectedFingerprint = preview.proposed.fingerprint;
      if (!expectedFingerprint) return;

      let submittedFingerprint = expectedFingerprint;
      if (preview.firstTrust) {
        const normalized = normalizeTeamFingerprint(fingerprintDraft);
        if (!normalized) {
          setFingerprintError(
            "请输入完整的 64 位十六进制公钥指纹（仅限 0-9 与 a-f）。",
          );
          return;
        }
        if (normalized !== expectedFingerprint) {
          setFingerprintError(
            "输入的公钥指纹与待导入规范包不一致，请通过其他渠道重新核实后再试。",
          );
          return;
        }
        submittedFingerprint = normalized;
      }

      setFingerprintError(null);
      const epoch = requestEpochRef.current + 1;
      requestEpochRef.current = epoch;
      inFlightOpRef.current = "accept";
      setBusyOp("accept");
      setBusyLabel(
        preview.proposed.state === "revoked"
          ? "正在本机应用团队撤权包…"
          : "正在本机应用团队规范包…",
      );
      setNotice(null);

      let timedOut = false;
      const timer = window.setTimeout(() => {
        if (requestEpochRef.current !== epoch) return;
        timedOut = true;
        requestEpochRef.current += 1;
        inFlightOpRef.current = null;
        setBusyOp(null);
        setBusyLabel(null);
        setPreview(null);
        setFingerprintDraft("");
        setVerificationRequired(true);
        setNotice({
          tone: "error",
          text: "应用规范包超时，无法核实本机状态是否已变更。请先点击「刷新状态」重新核实。",
        });
      }, REQUEST_TIMEOUT_MS);

      try {
        const raw = await port.accept(scope, {
          token: preview.token,
          fingerprint: submittedFingerprint,
        });
        if (requestEpochRef.current !== epoch || timedOut) return;
        const parsed = expireTeam(parseTeam(raw, scope));
        if (
          !parsed ||
          parsed.state === "none" ||
          parsed.fingerprint !== submittedFingerprint ||
          parsed.organizationId !== preview.proposed.organizationId ||
          parsed.generation !== preview.proposed.generation ||
          (parsed.state !== "pending" &&
            parsed.state !== preview.proposed.state &&
            !(
              preview.proposed.state === "active" && parsed.state === "expired"
            ))
        ) {
          setPreview(null);
          setFingerprintDraft("");
          setVerificationRequired(true);
          setNotice({
            tone: "error",
            text: "返回的数据与本次提交不匹配，已暂停后续变更，请点击「刷新状态」核实本机状态。",
          });
          return;
        }
        setTeam(parsed);
        setPreview(null);
        setFingerprintDraft("");
        setFingerprintError(null);
        setNotice({
          tone: parsed.state === "pending" ? "warning" : "info",
          text:
            parsed.state === "revoked"
              ? "已在本机工作台应用团队撤权包并停用旧规范；个人笔记与指令不受影响，仍需管理员在上游撤销长期密钥。"
              : parsed.state === "pending"
                ? "已提交规范包变更，本机清理仍待核对，请点击「刷新状态」核实本机状态。"
                : parsed.state === "expired"
                  ? "这份规范包已到期，请向管理员获取新版本。"
                  : "团队规范包已在 FyAgent 本机工作台生效。",
        });
      } catch (error) {
        if (requestEpochRef.current !== epoch || timedOut) return;
        const described = describeTeamError(error, "accept");
        if (described.lockWrites) {
          setVerificationRequired(true);
          setPreview(null);
          setFingerprintDraft("");
        }
        setNotice({ tone: "error", text: described.message });
      } finally {
        window.clearTimeout(timer);
        if (requestEpochRef.current === epoch && !timedOut) {
          inFlightOpRef.current = null;
          setBusyOp(null);
          setBusyLabel(null);
        }
      }
    },
    [
      fingerprintDraft,
      port,
      preview,
      scope,
      subsequentFingerprintConflict,
      verificationRequired,
    ],
  );

  const handleRevokeConfirm = useCallback(async () => {
    if (
      !team ||
      team.organizationId === null ||
      team.generation < 1 ||
      !revokeConsent ||
      inFlightOpRef.current !== null ||
      verificationRequired
    ) {
      return;
    }

    const request = {
      organizationId: team.organizationId,
      generation: team.generation,
      explicitConsent: true as const,
    };
    const epoch = requestEpochRef.current + 1;
    requestEpochRef.current = epoch;
    inFlightOpRef.current = "revoke";
    setBusyOp("revoke");
    setBusyLabel("正在 FyAgent 本机工作台执行撤权…");
    setNotice(null);

    let timedOut = false;
    const timer = window.setTimeout(() => {
      if (requestEpochRef.current !== epoch) return;
      timedOut = true;
      requestEpochRef.current += 1;
      inFlightOpRef.current = null;
      setBusyOp(null);
      setBusyLabel(null);
      setRevokeOpen(false);
      setRevokeConsent(false);
      setVerificationRequired(true);
      setNotice({
        tone: "error",
        text: "本机撤权超时，无法核实是否已生效。请先点击「刷新状态」核实本机状态。",
      });
    }, REQUEST_TIMEOUT_MS);

    try {
      const raw = await port.revoke(scope, request);
      if (requestEpochRef.current !== epoch || timedOut) return;
      const parsed = expireTeam(parseTeam(raw, scope));
      if (
        !parsed ||
        (parsed.state !== "revoked" && parsed.state !== "pending") ||
        parsed.organizationId !== request.organizationId ||
        parsed.generation < request.generation
      ) {
        setRevokeOpen(false);
        setRevokeConsent(false);
        setVerificationRequired(true);
        setNotice({
          tone: "error",
          text: "返回的撤权状态异常，已暂停后续变更，请点击「刷新状态」核实本机状态。",
        });
        return;
      }
      setTeam(parsed);
      setRevokeOpen(false);
      setRevokeConsent(false);
      setNotice({
        tone: parsed.state === "pending" ? "warning" : "info",
        text:
          parsed.state === "pending"
            ? "已提交本机撤权，本机清理仍待核对。请点击「刷新状态」重新核实，并提醒管理员在上游撤销长期密钥。"
            : "已在本机工作台停用团队规范与连接权限；你的个人笔记和指令不受影响，仍需管理员在上游撤销长期密钥。",
      });
    } catch (error) {
      if (requestEpochRef.current !== epoch || timedOut) return;
      const described = describeTeamError(error, "revoke");
      if (described.lockWrites) {
        setVerificationRequired(true);
        setRevokeOpen(false);
        setRevokeConsent(false);
      }
      setNotice({ tone: "error", text: described.message });
    } finally {
      window.clearTimeout(timer);
      if (requestEpochRef.current === epoch && !timedOut) {
        inFlightOpRef.current = null;
        setBusyOp(null);
        setBusyLabel(null);
      }
    }
  }, [port, revokeConsent, scope, team, verificationRequired]);

  const handleReviewKeyDown = useCallback(
    (event: KeyboardEvent<HTMLElement>, kind: "preview" | "revoke") => {
      if (event.key !== "Escape" || busyOp !== null) return;
      event.preventDefault();
      event.stopPropagation();
      if (kind === "preview") {
        closePreview(true);
      } else {
        closeRevoke(true);
      }
    },
    [busyOp, closePreview, closeRevoke],
  );

  const rulesDiff = useMemo(
    () => (preview ? diffTeamRules(team, preview.proposed) : null),
    [preview, team],
  );
  const bansDiff = useMemo(
    () => (preview ? diffTeamBans(team, preview.proposed) : null),
    [preview, team],
  );

  if (!visible) return null;

  if (verificationRequired) {
    return (
      <div className="fy-workbench-team" data-testid="workbench-team">
        <div className="fy-wt-toolbar">
          <Badge tone="warning">结果待核对</Badge>
          <Button disabled>选择团队规范包</Button>
          <Button disabled={busyOp !== null} onClick={() => void runRead(true)}>
            刷新状态
          </Button>
        </div>
        <InlineNotice tone="error">
          {notice?.text ?? "暂时无法确定规范是否已更改，请刷新状态后核对。"}
        </InlineNotice>
      </div>
    );
  }
  const isBusy = busyOp !== null;
  const writesLocked = isBusy || verificationRequired;
  const stateMeta = team ? TEAM_STATE_META[team.state] : null;
  const driftMessage = team ? TEAM_DRIFT_MESSAGE[team.drift] : null;
  const canRevoke =
    team !== null &&
    (team.state === "active" ||
      team.state === "expired" ||
      team.state === "pending") &&
    team.organizationId !== null &&
    team.generation >= 1;
  const hasMetadata =
    team !== null &&
    team.state !== "none" &&
    (team.organizationId !== null ||
      team.fingerprint !== null ||
      team.generation > 0 ||
      team.expiresAtMs !== null);
  const pickLabel =
    team && team.state !== "none" ? "选择新规范包" : "选择团队规范包";

  return (
    <div className="fy-workbench-team" data-testid="workbench-team">
      <div className="fy-wt-toolbar">
        <div className="fy-wt-badges">
          {stateMeta ? (
            <Badge tone={stateMeta.tone}>{stateMeta.label}</Badge>
          ) : null}
          {isBusy && busyLabel ? (
            <span className="fy-wt-busy">
              <Spinner label={busyLabel} />
              <span>{busyLabel}</span>
            </span>
          ) : null}
        </div>
        <div className="fy-wt-actions">
          <Button
            ref={pickTriggerRef}
            className={
              team?.state === "none" ? "fy-control-button-primary" : undefined
            }
            disabled={writesLocked || preview !== null}
            onClick={() => void handlePreview()}
          >
            {pickLabel}
          </Button>
          <Button
            className={
              verificationRequired || team?.state === "pending"
                ? "fy-control-button-primary"
                : undefined
            }
            disabled={isBusy}
            onClick={() => void runRead(true)}
          >
            刷新状态
          </Button>
          {canRevoke ? (
            <Button
              ref={revokeTriggerRef}
              className="fy-control-button-danger"
              disabled={writesLocked || preview !== null || revokeOpen}
              onClick={() => {
                setNotice(null);
                setRevokeConsent(false);
                setRevokeOpen(true);
              }}
            >
              主动撤权
            </Button>
          ) : null}
        </div>
      </div>

      {notice ? (
        <InlineNotice tone={notice.tone}>{notice.text}</InlineNotice>
      ) : null}

      {driftMessage ? (
        <InlineNotice tone="warning">{driftMessage}</InlineNotice>
      ) : null}

      {team?.state === "expired" ? (
        <InlineNotice tone="warning">
          本机团队规范已超过有效期并停止生效，不再展示或应用旧规则。请向管理员获取新规范包，或点击「刷新状态」核实本机状态。
        </InlineNotice>
      ) : team?.state === "pending" ? (
        <InlineNotice tone="warning">
          本机停权或清理仍待核对，暂不展示旧规则。请点击「刷新状态」重新核实本机状态，核对前不假定清理已完成。
        </InlineNotice>
      ) : team?.state === "revoked" ? (
        <InlineNotice tone="info">
          已在 FyAgent
          本机工作台停用团队规范与连接权限，不再展示旧规则；你的个人笔记与指令不受影响，仍需管理员在上游撤销长期密钥。
        </InlineNotice>
      ) : null}

      {team === null ? (
        loadError ? (
          <EmptyState
            title="无法读取本机团队状态"
            description={loadError}
            actions={
              <Button disabled={isBusy} onClick={() => void runRead(true)}>
                刷新状态
              </Button>
            }
          />
        ) : (
          <div className="fy-wt-loading">
            <Spinner label="正在读取本机团队状态" />
          </div>
        )
      ) : preview ? (
        <section
          className="fy-wt-card fy-wt-preview"
          role="region"
          aria-label="规范包变更预览"
          data-team-review=""
          onKeyDown={(event) => handleReviewKeyDown(event, "preview")}
        >
          <div className="fy-wt-section-head">
            <h3>
              {preview.proposed.state === "revoked"
                ? "团队撤权包预览"
                : "团队规范包预览"}
            </h3>
            <div className="fy-wt-badges">
              <Badge
                tone={
                  preview.proposed.state === "revoked" ? "danger" : "accent"
                }
              >
                {preview.firstTrust ? "首次信任" : "已绑定组织更新"}
              </Badge>
              <Badge tone="neutral">确认前不会生效</Badge>
            </div>
          </div>

          <InlineNotice
            tone={preview.proposed.state === "revoked" ? "warning" : "info"}
          >
            {preview.proposed.state === "revoked"
              ? "这是团队撤权包。确认后，本机工作台的所有项目都会停用团队规范与连接权限，无法再次启用该组织。个人笔记与指令不受影响，仍需管理员在上游撤销长期密钥。"
              : "请先核对下方与当前本机状态的差异、只读规范、禁用项与有效期；确认前不会改动本机设置。"}
          </InlineNotice>

          {subsequentFingerprintConflict ? (
            <InlineNotice tone="error">
              待导入规范包的公钥指纹与当前本机已绑定组织不一致，已阻止直接更新。请联系管理员核实。切换到其他组织前，请先撤销当前组织的权限。
            </InlineNotice>
          ) : null}

          <dl className="fy-wt-diff-grid">
            <div className="fy-wt-diff-row">
              <dt>状态变化</dt>
              <dd>
                {TEAM_STATE_META[team.state].label} →{" "}
                {TEAM_STATE_META[preview.proposed.state].label}
              </dd>
            </div>
            <div className="fy-wt-diff-row">
              <dt>规范代次</dt>
              <dd>
                第 {team.generation} 代 → 第 {preview.proposed.generation} 代
              </dd>
            </div>
            <div className="fy-wt-diff-row">
              <dt>组织标识</dt>
              <dd className="fy-wt-mono">
                {team.organizationId ?? "无"} →{" "}
                {preview.proposed.organizationId ?? "无"}
              </dd>
            </div>
            <div className="fy-wt-diff-row">
              <dt>有效期（时限）</dt>
              <dd>
                {formatTeamTimestamp(team.expiresAtMs)} →{" "}
                {formatTeamTimestamp(preview.proposed.expiresAtMs)}
              </dd>
            </div>
            <div className="fy-wt-diff-row fy-wt-diff-row-wide">
              <dt>公钥指纹</dt>
              <dd>
                {preview.firstTrust ? (
                  <span>
                    首次信任，请通过其他独立渠道核实后在下方完整手填 64
                    位十六进制公钥指纹。
                  </span>
                ) : (
                  <code className="fy-wt-code">
                    {preview.proposed.fingerprint}
                  </code>
                )}
              </dd>
            </div>
          </dl>

          {preview.proposed.state === "active" && rulesDiff ? (
            <div className="fy-wt-block">
              <div className="fy-wt-section-head">
                <h4>规范包内容（只读）</h4>
                <div className="fy-wt-badges">
                  <Badge tone="neutral">
                    共 {preview.proposed.rules.length} 条
                  </Badge>
                  {rulesDiff.addedCount > 0 ? (
                    <Badge tone="accent">新增 {rulesDiff.addedCount}</Badge>
                  ) : null}
                  {rulesDiff.changedCount > 0 ? (
                    <Badge tone="warning">变更 {rulesDiff.changedCount}</Badge>
                  ) : null}
                  {rulesDiff.removedCount > 0 ? (
                    <Badge tone="danger">移除 {rulesDiff.removedCount}</Badge>
                  ) : null}
                </div>
              </div>
              {rulesDiff.entries.length === 0 ? (
                <p className="fy-wt-muted">新规范包未包含额外文字规范。</p>
              ) : (
                <ul className="fy-wt-rule-list">
                  {rulesDiff.entries.map(({ rule, status }) => (
                    <li key={rule.id} className="fy-wt-rule-item">
                      <div className="fy-wt-rule-head">
                        <strong>{rule.key}</strong>
                        <div className="fy-wt-badges">
                          <Badge tone={rule.required ? "accent" : "neutral"}>
                            {rule.required ? "必选" : "建议"}
                          </Badge>
                          {status === "added" ? (
                            <Badge tone="accent">新增</Badge>
                          ) : status === "changed" ? (
                            <Badge tone="warning">变更</Badge>
                          ) : (
                            <Badge tone="neutral">不变</Badge>
                          )}
                        </div>
                      </div>
                      <p className="fy-wt-rule-text">{rule.text}</p>
                    </li>
                  ))}
                </ul>
              )}
              {rulesDiff.removed.length > 0 ? (
                <p className="fy-wt-muted">
                  本次将移除旧规范：
                  {rulesDiff.removed.map((item) => item.key).join("、")}
                </p>
              ) : null}
            </div>
          ) : null}

          {bansDiff ? (
            <div className="fy-wt-block">
              <div className="fy-wt-section-head">
                <h4>禁用项（只读）</h4>
                <div className="fy-wt-badges">
                  <Badge tone="neutral">
                    共 {preview.proposed.bans.length} 项
                  </Badge>
                  {bansDiff.added.length > 0 ? (
                    <Badge tone="warning">新增 {bansDiff.added.length}</Badge>
                  ) : null}
                  {bansDiff.removed.length > 0 ? (
                    <Badge tone="neutral">移除 {bansDiff.removed.length}</Badge>
                  ) : null}
                </div>
              </div>
              <BanList bans={preview.proposed.bans} />
            </div>
          ) : null}

          <form
            className="fy-wt-confirm-form"
            onSubmit={(event) => void handleAcceptSubmit(event)}
          >
            {preview.firstTrust ? (
              <div className="fy-wt-field">
                <label className="fy-wt-label" htmlFor={fpInputId}>
                  请手填完整公钥指纹（64 位十六进制）
                </label>
                <p id={fpHintId} className="fy-wt-muted">
                  请通过其他独立渠道（如管理员公告、当面或企业通讯录）核实组织公钥指纹，再手动输入完整
                  64 位字符；提交时将自动转为小写并校验。
                </p>
                <Input
                  id={fpInputId}
                  value={fingerprintDraft}
                  autoComplete="off"
                  spellCheck={false}
                  disabled={isBusy}
                  placeholder="输入 64 位十六进制公钥指纹"
                  aria-invalid={fingerprintError !== null}
                  aria-describedby={fingerprintError ? fpErrorId : fpHintId}
                  onChange={(event) => {
                    setFingerprintDraft(event.target.value);
                    if (fingerprintError) setFingerprintError(null);
                  }}
                />
                {fingerprintError ? (
                  <div
                    id={fpErrorId}
                    className="fy-control-field-error"
                    role="alert"
                  >
                    {fingerprintError}
                  </div>
                ) : null}
              </div>
            ) : (
              <p className="fy-wt-muted">
                已匹配本机已绑定公钥指纹，仍需你明确确认后才会在本机工作台应用。
              </p>
            )}

            <div className="fy-wt-form-actions">
              <Button
                ref={previewCancelRef}
                disabled={isBusy}
                onClick={() => closePreview(true)}
              >
                取消
              </Button>
              <Button
                type="submit"
                className={
                  preview.proposed.state === "revoked"
                    ? "fy-control-button-danger"
                    : "fy-control-button-primary"
                }
                disabled={isBusy || subsequentFingerprintConflict}
              >
                {preview.firstTrust
                  ? preview.proposed.state === "revoked"
                    ? "确认信任并停用团队规范"
                    : "确认信任并应用"
                  : preview.proposed.state === "revoked"
                    ? "确认停用团队规范"
                    : "确认更新规范"}
              </Button>
            </div>
          </form>
        </section>
      ) : revokeOpen && canRevoke ? (
        <section
          className="fy-wt-card fy-wt-card-danger"
          role="region"
          aria-label="确认主动撤权"
          data-team-review=""
          onKeyDown={(event) => handleReviewKeyDown(event, "revoke")}
        >
          <div className="fy-wt-section-head">
            <h3>确认主动撤权</h3>
            <Badge tone="danger">仅作用于本机工作台</Badge>
          </div>
          <ul className="fy-wt-disclosure-list">
            <li>
              仅覆盖 FyAgent
              本机工作台，不代表远端服务或整台设备上的其他软件已同步撤权。
            </li>
            <li>
              确认后，本机工作台的所有项目都会停用该组织的团队规范与连接权限。旧规则将被清除，此组织的规范包无法再次启用。加入其他组织时，请重新核对签名指纹。
            </li>
            <li>
              不影响你的个人笔记、个人工作方法和指令，这些个人资料仍保留在本机。
            </li>
            <li>
              本机撤权无法吊销上游凭证，仍需管理员在上游撤销长期密钥与团队访问权限。
            </li>
          </ul>
          <label className="fy-wt-consent">
            <Checkbox
              checked={revokeConsent}
              disabled={isBusy}
              aria-label="我已了解仅覆盖 FyAgent 本机工作台并确认主动撤权"
              onCheckedChange={(checked) => setRevokeConsent(Boolean(checked))}
            />
            <span>
              我已了解仅覆盖 FyAgent
              本机工作台，确认停用团队规范与连接权限，并知晓仍需管理员在上游撤销长期密钥。
            </span>
          </label>
          <div className="fy-wt-form-actions">
            <Button
              ref={revokeCancelRef}
              disabled={isBusy}
              onClick={() => closeRevoke(true)}
            >
              取消
            </Button>
            <Button
              className="fy-control-button-danger"
              disabled={isBusy || !revokeConsent}
              onClick={() => void handleRevokeConfirm()}
            >
              确认主动撤权
            </Button>
          </div>
        </section>
      ) : team.state === "none" ? (
        <EmptyState
          title="当前项目未接入团队规范"
          description="可选择本地团队规范包进行预览核对；确认前不会生效，也不会改动你的个人笔记和指令。"
        />
      ) : (
        <>
          {hasMetadata ? (
            <section className="fy-wt-card" aria-label="团队绑定信息">
              <h3>团队绑定信息</h3>
              <dl className="fy-wt-meta-grid">
                <div className="fy-wt-diff-row">
                  <dt>组织标识</dt>
                  <dd className="fy-wt-mono">{team.organizationId ?? "无"}</dd>
                </div>
                <div className="fy-wt-diff-row">
                  <dt>规范代次</dt>
                  <dd>第 {team.generation} 代</dd>
                </div>
                <div className="fy-wt-diff-row">
                  <dt>{team.state === "active" ? "有效期至" : "原过期时间"}</dt>
                  <dd>{formatTeamTimestamp(team.expiresAtMs)}</dd>
                </div>
                <div className="fy-wt-diff-row fy-wt-diff-row-wide">
                  <dt>公钥指纹</dt>
                  <dd>
                    <code className="fy-wt-code">
                      {team.fingerprint ?? "未绑定"}
                    </code>
                  </dd>
                </div>
              </dl>
              <p className="fy-wt-muted">
                当前仅核实 FyAgent 本机工作台状态，不代表远端服务状态。
              </p>
            </section>
          ) : null}

          {team.state === "active" ? (
            <>
              <section className="fy-wt-card" aria-label="团队规范（只读）">
                <div className="fy-wt-section-head">
                  <h3>团队规范（只读）</h3>
                  <Badge tone="neutral">共 {team.rules.length} 条</Badge>
                </div>
                {team.rules.length === 0 ? (
                  <p className="fy-wt-muted">当前规范包未包含额外文字规范。</p>
                ) : (
                  <ul className="fy-wt-rule-list">
                    {team.rules.map((rule) => (
                      <li key={rule.id} className="fy-wt-rule-item">
                        <div className="fy-wt-rule-head">
                          <strong>{rule.key}</strong>
                          <Badge tone={rule.required ? "accent" : "neutral"}>
                            {rule.required ? "必选" : "建议"}
                          </Badge>
                        </div>
                        <p className="fy-wt-rule-text">{rule.text}</p>
                      </li>
                    ))}
                  </ul>
                )}
              </section>

              <section className="fy-wt-card" aria-label="禁用项（只读）">
                <div className="fy-wt-section-head">
                  <h3>禁用项（只读）</h3>
                  <Badge tone="neutral">共 {team.bans.length} 项</Badge>
                </div>
                <BanList bans={team.bans} />
              </section>
            </>
          ) : team.bans.length > 0 ? (
            <section className="fy-wt-card" aria-label="当前本机禁用项（只读）">
              <div className="fy-wt-section-head">
                <h3>当前本机禁用项（只读）</h3>
                <Badge tone="neutral">共 {team.bans.length} 项</Badge>
              </div>
              <BanList bans={team.bans} />
            </section>
          ) : null}
        </>
      )}
    </div>
  );
}

export function WorkbenchTeam({ scope, active, port }: WorkbenchTeamProps) {
  const visible = usePersistentVisibility() && active;
  if (!isTeamScope(scope)) {
    if (!visible) return null;
    return (
      <div className="fy-workbench-team" data-testid="workbench-team">
        <InlineNotice tone="error">
          项目标识无效，无法读取或管理该项目的团队规范。
        </InlineNotice>
      </div>
    );
  }
  return (
    <WorkbenchTeamWorkspace
      key={scope}
      scope={scope}
      visible={visible}
      port={port}
    />
  );
}
