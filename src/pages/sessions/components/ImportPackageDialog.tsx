import {
  useState,
  useRef,
  useId,
  useEffect,
  useCallback,
  type DragEvent,
} from "react";
import { FolderOpenIcon } from "@phosphor-icons/react/dist/csr/FolderOpen";
import { CheckCircleIcon } from "@phosphor-icons/react/dist/csr/CheckCircle";
import { UploadSimpleIcon } from "@phosphor-icons/react/dist/csr/UploadSimple";
import { WarningIcon } from "@phosphor-icons/react/dist/csr/Warning";
import { XCircleIcon } from "@phosphor-icons/react/dist/csr/XCircle";
import { PlayIcon } from "@phosphor-icons/react/dist/csr/Play";

import { Dialog } from "../../../shared/ui/Dialog";
import { Button } from "../../../shared/ui/Button";
import { usePersistentVisibility } from "../../../shared/ui/PersistentSurface";
import { Checkbox, Spinner } from "../../../shared/ui/primitives";
import type { DialogOriginRef } from "../../../shared/ui/dialogOrigin";
import { useVisibleFocus } from "../../../shared/ui/useVisibleFocus";
import { subscribeNativeFileDrop } from "../../../shared/platform/fileDrop";
import { FailureFeedback } from "./FailureFeedback";
import { SessionEvidenceDetails } from "./SessionEvidenceDetails";
import { getProviderOpenGuide } from "../provider-guides";
import {
  canRetryRestoreRequest,
  hasUnconfirmedRestore,
  isPreClaimRestoreCode,
  isPreClaimRestoreRejection,
  preClaimRestoreFeedback,
  readFailureFeedback,
  receiptsForRestoreRequest,
  restoreAttemptFeedback,
  unresolvedRestoreFeedback,
  type SessionFailureFeedback,
} from "../failure-feedback";
import type {
  LocalProviderProbe,
  ReadSessionPackageResult,
  RestoreAttempt,
  RestoreRequest,
  RestoreRequestKind,
} from "../../../shared/features/session-migration";
import {
  classifyRestoreResults,
  computeRestoreBindingKey,
  isProviderRestoreSupported,
  parseMigrationError,
  PROVIDER_LABELS,
  RESTORE_STAGE_LABELS,
} from "../../../shared/features/session-migration";

const SUPPORTED_PACKAGE_EXTENSION = /\.(?:json|fyagent-session)$/i;
const DROP_DEDUP_WINDOW_MS = 400;
const READBACK_NEXT_STEP =
  "草稿和已写入记录已保留。可点击「重新校验」或重新核对导入结果，不再次写入。";

function readbackMismatchFeedback(
  attempt: RestoreAttempt,
): SessionFailureFeedback {
  return {
    ...restoreAttemptFeedback(attempt),
    phase: "目标历史核对未通过",
    message: parseMigrationError(attempt.lastError).message,
    nextStep: READBACK_NEXT_STEP,
  };
}

function readbackCallFeedback(
  attempt: RestoreAttempt,
  error: unknown,
): SessionFailureFeedback {
  return {
    ...restoreAttemptFeedback(attempt),
    phase: "无法读取目标历史",
    message: parseMigrationError(error).message,
    nextStep: READBACK_NEXT_STEP,
  };
}

// The banner follows the first written card that still has a readback error.
function firstReadbackFailure(
  attempts: RestoreAttempt[],
  errors: ReadonlyMap<string, SessionFailureFeedback>,
): SessionFailureFeedback | null {
  for (const attempt of attempts) {
    if (attempt.stage !== "nativeWritten") continue;
    const recorded = errors.get(attempt.attemptId);
    if (recorded) return recorded;
    if (attempt.lastError) return readbackMismatchFeedback(attempt);
  }
  return null;
}

function isSupportedPackagePath(candidate: string): boolean {
  return SUPPORTED_PACKAGE_EXTENSION.test(candidate.trim());
}

type DecodedFileUri = { path: string } | { remote: true } | null;

function decodeFileUriToPath(uri: string): DecodedFileUri {
  if (!uri.toLowerCase().startsWith("file://")) return null;
  try {
    const parsed = new URL(uri);
    if (parsed.protocol !== "file:") return null;
    const host = parsed.hostname.toLowerCase();
    if (host !== "" && host !== "localhost") {
      return { remote: true };
    }
    let decoded = decodeURIComponent(parsed.pathname);
    // Strip leading slash before Windows drive letters like /C:/foo/bar.json
    if (/^\/[A-Za-z]:\//.test(decoded)) {
      decoded = decoded.slice(1);
    }
    return decoded ? { path: decoded } : null;
  } catch {
    return null;
  }
}

function extractDroppedPackage(dataTransfer: DataTransfer): {
  path?: string;
  unsupportedName?: string;
  unresolvableName?: string;
  unsupportedRemoteUri?: string;
} {
  // When File objects are present, never fall back to text/uri-list or
  // text/plain so a standard File cannot be mixed with an unrelated URI.
  if (dataTransfer.files && dataTransfer.files.length > 0) {
    const file = dataTransfer.files[0];
    const nativePath = (file as File & { path?: string }).path?.trim();
    if (nativePath) {
      return isSupportedPackagePath(nativePath)
        ? { path: nativePath }
        : { unsupportedName: file.name || nativePath };
    }
    if (file.name && !isSupportedPackagePath(file.name)) {
      return { unsupportedName: file.name };
    }
    return { unresolvableName: file.name || "会话包文件" };
  }

  const uriList = dataTransfer.getData("text/uri-list")?.trim();
  if (uriList) {
    const firstUri = uriList
      .split(/\r?\n/)
      .map((line) => line.trim())
      .find((line) => line.length > 0 && !line.startsWith("#"));
    if (firstUri) {
      const decoded = decodeFileUriToPath(firstUri);
      if (decoded && "remote" in decoded) {
        return { unsupportedRemoteUri: firstUri };
      }
      if (decoded && "path" in decoded) {
        return isSupportedPackagePath(decoded.path)
          ? { path: decoded.path }
          : { unsupportedName: decoded.path };
      }
    }
  }

  const plainText = dataTransfer.getData("text/plain")?.trim();
  if (plainText) {
    const firstLine = plainText.split(/\r?\n/)[0]?.trim() ?? "";
    if (firstLine.toLowerCase().startsWith("file://")) {
      const fromUri = decodeFileUriToPath(firstLine);
      if (fromUri && "remote" in fromUri) {
        return { unsupportedRemoteUri: firstLine };
      }
      if (fromUri && "path" in fromUri) {
        return isSupportedPackagePath(fromUri.path)
          ? { path: fromUri.path }
          : { unsupportedName: fromUri.path };
      }
      return {};
    }
    if (
      firstLine.startsWith("/") ||
      firstLine.startsWith("~/") ||
      /^[A-Za-z]:[/\\]/.test(firstLine)
    ) {
      return isSupportedPackagePath(firstLine)
        ? { path: firstLine }
        : { unsupportedName: firstLine };
    }
  }

  return {};
}

export interface RestoredOpenTarget {
  providerId: string;
  nativeSessionId?: string;
}

export interface ImportPackageDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onReadPackage: (path: string) => Promise<ReadSessionPackageResult>;
  onRestore: (request: RestoreRequest) => Promise<RestoreAttempt[]>;
  onPickPackageFile: () => Promise<string | null>;
  onPickDirectory: () => Promise<string | null>;
  localProbes: Record<string, LocalProviderProbe> | null;
  initialTargetWorkspace?: string;
  originRef: DialogOriginRef | undefined;
  onImportSuccess?: (
    attempts: RestoreAttempt[],
    meta?: {
      autoVerified: boolean;
      completeSelection?: boolean;
      packageKey?: string;
      requestId?: string;
    },
  ) => void;
  onReviewRestore?: () => Promise<RestoreAttempt[]>;
  onReviewResolved?: (attempts: RestoreAttempt[], requestId?: string) => void;
  onVerifyReadback?: (attemptId: string) => Promise<RestoreAttempt>;
  onOpenRestoredSession?: (
    attemptId: string,
    target?: RestoredOpenTarget,
  ) => Promise<void>;
}

export function ImportPackageDialog({
  open,
  onOpenChange,
  onReadPackage,
  onRestore,
  onPickPackageFile,
  onPickDirectory,
  localProbes,
  initialTargetWorkspace,
  originRef,
  onImportSuccess,
  onReviewRestore,
  onReviewResolved,
  onVerifyReadback,
  onOpenRestoredSession,
}: ImportPackageDialogProps) {
  const dialogId = useId();
  const [packagePath, setPackagePath] = useState("");
  const [isReading, setIsReading] = useState(false);
  const [isDragOver, setIsDragOver] = useState(false);
  const [readResult, setReadResult] = useState<ReadSessionPackageResult | null>(
    null,
  );
  const [readError, setReadError] = useState<SessionFailureFeedback | null>(
    null,
  );

  // Target provider and snapshots selection
  const [selectedTargetProviderId, setSelectedTargetProviderId] =
    useState<string>("");
  const [selectedSnapshotIds, setSelectedSnapshotIds] = useState<Set<string>>(
    new Set(),
  );

  // Target workspace & duplicate conflict policy
  const [targetWorkspace, setTargetWorkspace] = useState(
    initialTargetWorkspace || "",
  );
  const [conflictOption, setConflictOption] =
    useState<RestoreRequestKind>("defaultImport");

  // Restore execution state & idempotency tracking
  const [isRestoring, setIsRestoring] = useState(false);
  const [isAutoVerifying, setIsAutoVerifying] = useState(false);
  const [restoreError, setRestoreError] =
    useState<SessionFailureFeedback | null>(null);
  const [restoreResult, setRestoreResult] = useState<RestoreAttempt[] | null>(
    null,
  );

  // Fixed requestId per confirmed binding parameters (for retry idempotency)
  const bindingKeyRef = useRef<string>("");
  const requestIdRef = useRef<string>("");
  const frozenRequestRef = useRef<RestoreRequest | null>(null);
  const notifiedSuccessKeyRef = useRef<string | null>(null);
  const [frozenRequest, setFrozenRequest] = useState<RestoreRequest | null>(
    null,
  );
  const activeExecutionTokenRef = useRef<number>(0);
  const readingRef = useRef(false);
  const recentDropRef = useRef<{ path: string; at: number } | null>(null);
  const packageInputRef = useRef<HTMLInputElement>(null);
  const workspaceInputRef = useRef<HTMLInputElement>(null);
  const [hasActiveUnconfirmedWrite, setHasActiveUnconfirmedWrite] =
    useState(false);
  const [reviewing, setReviewing] = useState(false);
  const [verifyingAttemptIds, setVerifyingAttemptIds] = useState<
    ReadonlySet<string>
  >(() => new Set());
  const [readbackErrors, setReadbackErrors] = useState<
    ReadonlyMap<string, SessionFailureFeedback>
  >(() => new Map());
  const [workspaceFocusRequest, setWorkspaceFocusRequest] = useState(0);
  const restoreResultRef = useRef<RestoreAttempt[] | null>(null);
  const readbackErrorsRef = useRef<ReadonlyMap<string, SessionFailureFeedback>>(
    new Map(),
  );
  const hasActiveUnconfirmedWriteRef = useRef(false);
  const isRestoringRef = useRef(false);
  const isAutoVerifyingRef = useRef(false);
  const reviewingRef = useRef(false);
  const verifyingAttemptIdsRef = useRef<Set<string>>(new Set());

  const updateRestoreResult = useCallback((next: RestoreAttempt[] | null) => {
    restoreResultRef.current = next;
    setRestoreResult(next);
  }, []);

  const updateReadbackErrors = useCallback(
    (next: ReadonlyMap<string, SessionFailureFeedback>) => {
      readbackErrorsRef.current = next;
      setReadbackErrors(next);
    },
    [],
  );

  const updateHasActiveUnconfirmedWrite = useCallback((next: boolean) => {
    hasActiveUnconfirmedWriteRef.current = next;
    setHasActiveUnconfirmedWrite(next);
  }, []);

  const updateIsRestoring = useCallback((next: boolean) => {
    isRestoringRef.current = next;
    setIsRestoring(next);
  }, []);

  const updateIsAutoVerifying = useCallback((next: boolean) => {
    isAutoVerifyingRef.current = next;
    setIsAutoVerifying(next);
  }, []);

  const updateReviewing = useCallback((next: boolean) => {
    reviewingRef.current = next;
    setReviewing(next);
  }, []);

  const isBusyNow = useCallback(
    () =>
      isRestoringRef.current ||
      isAutoVerifyingRef.current ||
      reviewingRef.current ||
      verifyingAttemptIdsRef.current.size > 0,
    [],
  );

  const visibleFocus = useVisibleFocus();
  const surfaceVisible = usePersistentVisibility();
  const isVerifyingReadback = verifyingAttemptIds.size > 0;
  const isBusy =
    isRestoring || isAutoVerifying || reviewing || isVerifyingReadback;
  const bindingLocked = isBusy || hasActiveUnconfirmedWrite;
  const wasOpenRef = useRef(false);

  // Permanent mounting keeps unresolved operations, but a fresh opening must
  // still start from the currently selected session's workspace.
  useEffect(() => {
    const opening = open && !wasOpenRef.current;
    wasOpenRef.current = open;
    if (opening && !hasActiveUnconfirmedWrite && !frozenRequestRef.current) {
      setTargetWorkspace(initialTargetWorkspace || "");
    }
  }, [open, initialTargetWorkspace, hasActiveUnconfirmedWrite]);

  // A wrong workspace is fixed in place: land on its field after the failure
  // banner has mounted so the next action is one directory pick.
  useEffect(() => {
    if (workspaceFocusRequest === 0) return;
    const input = workspaceInputRef.current;
    if (!input || input.disabled) return;
    input.focus();
    input.select();
  }, [workspaceFocusRequest]);

  // When target provider selection changes, update snapshot selection
  const handleTargetProviderChange = (newProvider: string) => {
    if (bindingLocked || !readResult) return;
    setSelectedTargetProviderId(newProvider);
    const matchingSnapshots = readResult.package.sessions
      .filter((s) => s.origin.providerId === newProvider)
      .map((s) => s.snapshotId);
    setSelectedSnapshotIds(new Set(matchingSnapshots));
  };

  const handleToggleSnapshot = (snapshotId: string) => {
    if (bindingLocked) return;
    setSelectedSnapshotIds((prev) => {
      const next = new Set(prev);
      if (next.has(snapshotId)) {
        next.delete(snapshotId);
      } else {
        next.add(snapshotId);
      }
      return next;
    });
  };

  const handlePickPackageFile = async () => {
    if (bindingLocked) return;
    const token = activeExecutionTokenRef.current;
    try {
      const file = await onPickPackageFile();
      if (token !== activeExecutionTokenRef.current) return;
      if (file) {
        setPackagePath(file);
        setReadError(null);
      }
    } catch (err) {
      if (token !== activeExecutionTokenRef.current) return;
      setReadError(readFailureFeedback(err, "selection"));
    }
  };

  const clearAttemptContext = useCallback(() => {
    bindingKeyRef.current = "";
    requestIdRef.current = "";
    frozenRequestRef.current = null;
    notifiedSuccessKeyRef.current = null;
    verifyingAttemptIdsRef.current.clear();
    setVerifyingAttemptIds(new Set());
    setFrozenRequest(null);
    updateRestoreResult(null);
    setRestoreError(null);
    updateReadbackErrors(new Map());
    updateHasActiveUnconfirmedWrite(false);
  }, [
    updateHasActiveUnconfirmedWrite,
    updateReadbackErrors,
    updateRestoreResult,
  ]);

  const computeSuccessKey = (
    pkgKey: string | undefined,
    attempts: RestoreAttempt[],
  ) =>
    `${pkgKey ?? ""}::${attempts
      .map((a) => `${a.attemptId}:${a.stage}`)
      .sort()
      .join(",")}`;

  const handleReadPackage = useCallback(
    async (overridePath?: string) => {
      if (
        bindingLocked ||
        isBusyNow() ||
        hasActiveUnconfirmedWriteRef.current ||
        readingRef.current
      )
        return;
      const resolvedPath = (overridePath ?? packagePath).trim();
      if (!resolvedPath) {
        setReadError({
          phase: "迁移包选择",
          message: "请选择或拖入迁移包文件",
          writeSummary: "未调用目标恢复，未写入目标会话。",
          nextStep: "拖入会话包文件或输入路径后重试解析。",
        });
        return;
      }
      readingRef.current = true;
      clearAttemptContext();
      setReadError(null);
      setIsReading(true);
      const token = ++activeExecutionTokenRef.current;
      try {
        const res = await onReadPackage(resolvedPath);
        if (token !== activeExecutionTokenRef.current) return;
        setReadResult(res);

        const distinct = Array.from(
          new Set(res.package.sessions.map((s) => s.origin.providerId)),
        );
        const initialProvider = distinct[0] || "codex";
        setSelectedTargetProviderId(initialProvider);

        const matchingSnapshots = res.package.sessions
          .filter((s) => s.origin.providerId === initialProvider)
          .map((s) => s.snapshotId);
        setSelectedSnapshotIds(new Set(matchingSnapshots));
        const existing = res.attempts.filter(
          (attempt) =>
            attempt.targetProviderId === initialProvider &&
            matchingSnapshots.includes(attempt.snapshotId),
        );
        if (existing.length > 0 && hasUnconfirmedRestore(existing)) {
          updateRestoreResult(existing);
          updateHasActiveUnconfirmedWrite(true);
        }
      } catch (err) {
        if (token !== activeExecutionTokenRef.current) return;
        setReadError(readFailureFeedback(err, "package"));
        setReadResult(null);
        setSelectedTargetProviderId("");
        setSelectedSnapshotIds(new Set());
      } finally {
        if (token === activeExecutionTokenRef.current) {
          readingRef.current = false;
          setIsReading(false);
        }
      }
    },
    [
      bindingLocked,
      clearAttemptContext,
      isBusyNow,
      onReadPackage,
      packagePath,
      updateHasActiveUnconfirmedWrite,
      updateRestoreResult,
    ],
  );

  const handleDroppedFilePath = useCallback(
    (droppedPath: string) => {
      if (bindingLocked || isReading || readingRef.current) return;
      const trimmed = droppedPath.trim();
      const now = Date.now();
      const recent = recentDropRef.current;
      if (
        recent &&
        recent.path === trimmed &&
        now - recent.at < DROP_DEDUP_WINDOW_MS
      ) {
        return;
      }
      recentDropRef.current = { path: trimmed, at: now };
      if (!isSupportedPackagePath(trimmed)) {
        setReadError({
          phase: "迁移包选择",
          message:
            "仅支持由 FyAgent 导出的 .json 或 .fyagent-session 会话包文件",
          writeSummary: "未调用目标恢复，未写入目标会话。",
          nextStep: "请拖入正确的会话包文件，或点击「选择文件」挑选导出包。",
        });
        return;
      }
      setPackagePath(trimmed);
      setReadError(null);
      void handleReadPackage(trimmed);
    },
    [bindingLocked, handleReadPackage, isReading],
  );

  // Subscribe to native Tauri webview drag-and-drop path events only when
  // this dialog is open on the currently visible persistent surface.
  const canAcceptFileDrop =
    open &&
    surfaceVisible &&
    !readResult &&
    !restoreResult &&
    !bindingLocked &&
    !isReading;
  const dragOverActive = canAcceptFileDrop && isDragOver;

  useEffect(() => {
    if (!canAcceptFileDrop) {
      return;
    }
    const unsubscribe = subscribeNativeFileDrop((event) => {
      if (event.type === "enter" || event.type === "over") {
        setIsDragOver(true);
      } else if (event.type === "leave") {
        setIsDragOver(false);
      } else if (event.type === "drop") {
        setIsDragOver(false);
        if (event.paths.length > 0) {
          const preferred =
            event.paths.find((item) => isSupportedPackagePath(item)) ??
            event.paths[0];
          handleDroppedFilePath(preferred);
        }
      }
    });
    return () => {
      unsubscribe();
      setIsDragOver(false);
    };
  }, [canAcceptFileDrop, handleDroppedFilePath]);

  const handleDropZoneDragEnter = (e: DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    e.stopPropagation();
    if (!canAcceptFileDrop) return;
    setIsDragOver(true);
  };

  const handleDropZoneDragOver = (e: DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    e.stopPropagation();
    if (!canAcceptFileDrop) return;
    e.dataTransfer.dropEffect = "copy";
    if (!isDragOver) setIsDragOver(true);
  };

  const handleDropZoneDragLeave = (e: DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    e.stopPropagation();
    if (e.currentTarget.contains(e.relatedTarget as Node | null)) return;
    setIsDragOver(false);
  };

  const handleDropZoneDrop = (e: DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    e.stopPropagation();
    setIsDragOver(false);
    if (!canAcceptFileDrop || readingRef.current) return;

    const extracted = extractDroppedPackage(e.dataTransfer);
    if (extracted.path) {
      handleDroppedFilePath(extracted.path);
      return;
    }
    if (extracted.unsupportedRemoteUri) {
      setReadError({
        phase: "迁移包选择",
        message: "暂不支持直接拖入网络共享路径，无法解析远程文件地址",
        writeSummary: "未调用目标恢复，未写入目标会话。",
        nextStep:
          "请将会话包复制到本机后拖入，或点击「选择文件」挑选本机 .json / .fyagent-session 文件。",
      });
      return;
    }
    if (extracted.unsupportedName) {
      setReadError({
        phase: "迁移包选择",
        message: `文件「${extracted.unsupportedName}」不是受支持的会话包格式（仅支持 .json 或 .fyagent-session）`,
        writeSummary: "未调用目标恢复，未写入目标会话。",
        nextStep:
          "请拖入由 FyAgent 导出的 .json 或 .fyagent-session 会话包，或点击「选择文件」。",
      });
      return;
    }
    if (extracted.unresolvableName) {
      setReadError({
        phase: "迁移包选择",
        message: `已识别文件「${extracted.unresolvableName}」，但当前拖放事件未提供本机完整路径`,
        writeSummary: "未调用目标恢复，未写入目标会话。",
        nextStep:
          "请点击「选择文件」打开系统文件选择器，挑选本机 .json 或 .fyagent-session 会话包。",
      });
    }
  };

  const handlePickFolder = async () => {
    if (bindingLocked) return;
    const token = activeExecutionTokenRef.current;
    try {
      const dir = await onPickDirectory();
      if (token !== activeExecutionTokenRef.current) return;
      if (dir) {
        setTargetWorkspace(dir);
      }
    } catch (err) {
      if (token !== activeExecutionTokenRef.current) return;
      setRestoreError(readFailureFeedback(err, "selection"));
    }
  };

  const runAutoReadback = async (
    initialAttempts: RestoreAttempt[],
    executionToken: number,
  ): Promise<{
    finalAttempts: RestoreAttempt[];
    readbackFailure: SessionFailureFeedback | null;
    readbackFailures: Map<string, SessionFailureFeedback>;
    ranAutoVerify: boolean;
  }> => {
    const readbackFailures = new Map<string, SessionFailureFeedback>();
    if (
      !onVerifyReadback ||
      !initialAttempts.some((item) => item.stage === "nativeWritten")
    ) {
      return {
        finalAttempts: initialAttempts,
        readbackFailure: null,
        readbackFailures,
        ranAutoVerify: false,
      };
    }

    updateIsAutoVerifying(true);
    const updatedAttempts: RestoreAttempt[] = [];
    const settle = () => ({
      finalAttempts: updatedAttempts,
      readbackFailure: firstReadbackFailure(updatedAttempts, readbackFailures),
      readbackFailures,
      ranAutoVerify: true,
    });

    try {
      for (const item of initialAttempts) {
        if (executionToken !== activeExecutionTokenRef.current) {
          return settle();
        }
        if (item.stage !== "nativeWritten") {
          updatedAttempts.push(item);
          continue;
        }
        try {
          const verified = await onVerifyReadback(item.attemptId);
          updatedAttempts.push(verified);
          if (verified.stage === "nativeWritten" && verified.lastError) {
            readbackFailures.set(
              verified.attemptId,
              readbackMismatchFeedback(verified),
            );
          }
        } catch (error) {
          updatedAttempts.push(item);
          readbackFailures.set(
            item.attemptId,
            readbackCallFeedback(item, error),
          );
        }
      }
      return settle();
    } finally {
      if (executionToken === activeExecutionTokenRef.current) {
        updateIsAutoVerifying(false);
      }
    }
  };

  // Check target provider capability via local probe
  const probeSupport = localProbes
    ? isProviderRestoreSupported(localProbes[selectedTargetProviderId])
    : { supported: false, reason: "正在重新核验本地客户端的恢复能力…" };

  // Available source providers in this package
  const availableSourceProviders = readResult
    ? Array.from(
        new Set(readResult.package.sessions.map((s) => s.origin.providerId)),
      )
    : [];

  // Filter sessions matching selected provider
  const candidateSessions = readResult
    ? readResult.package.sessions.filter(
        (s) => s.origin.providerId === selectedTargetProviderId,
      )
    : [];

  const handleExecuteRestore = async (retryRequest?: RestoreRequest) => {
    if (
      !readResult ||
      bindingLocked ||
      isBusyNow() ||
      hasActiveUnconfirmedWriteRef.current
    )
      return;
    const previousResult = restoreResultRef.current;
    if (
      retryRequest &&
      !canRetryRestoreRequest(previousResult || [], retryRequest)
    )
      return;
    if (!probeSupport.supported) {
      setRestoreError({
        phase: "目标能力拒绝",
        message: probeSupport.reason || "目标软件不支持恢复写入",
        writeSummary: "未调用目标恢复，未写入目标会话。",
        nextStep: "核验本地客户端版本与安装状态后再继续。",
      });
      return;
    }
    if (selectedSnapshotIds.size === 0) {
      setRestoreError({
        phase: "恢复前校验",
        message: "请至少选择一个要恢复的会话快照",
        writeSummary: "未调用目标恢复，未写入目标会话。",
        nextStep: "选择会话快照后重试同一动作。",
      });
      return;
    }
    if (!targetWorkspace.trim()) {
      setRestoreError({
        phase: "恢复前校验",
        message: "请选择当前机器上的工作区绝对目录",
        writeSummary: "未调用目标恢复，未写入目标会话。",
        nextStep: "修正工作区目录后重试同一动作。",
      });
      return;
    }

    notifiedSuccessKeyRef.current = null;
    updateRestoreResult(null);
    updateReadbackErrors(new Map());
    setRestoreError(null);
    updateIsRestoring(true);

    const executionToken = ++activeExecutionTokenRef.current;

    // Idempotency: compute deterministic binding key
    const bindingParams = {
      packagePath: packagePath.trim(),
      targetProviderId: selectedTargetProviderId,
      snapshotIds: Array.from(selectedSnapshotIds),
      targetWorkspace: targetWorkspace.trim(),
      requestKind: conflictOption,
    };
    const currentBindingKey = computeRestoreBindingKey(bindingParams);

    // Reuse existing requestId if binding parameters haven't changed
    let requestId = retryRequest?.requestId || requestIdRef.current;
    if (
      !retryRequest &&
      (currentBindingKey !== bindingKeyRef.current || !requestId)
    ) {
      requestId = crypto.randomUUID();
      bindingKeyRef.current = currentBindingKey;
    }
    requestIdRef.current = requestId;
    let restoreReplied = false;

    try {
      const request: RestoreRequest = retryRequest || {
        packagePath: packagePath.trim(),
        requestId,
        snapshotIds: Array.from(selectedSnapshotIds),
        targetProviderId: selectedTargetProviderId,
        targetWorkspace: targetWorkspace.trim(),
        requestKind: conflictOption,
      };
      frozenRequestRef.current = {
        ...request,
        snapshotIds: [...request.snapshotIds],
      };
      setFrozenRequest(frozenRequestRef.current);

      const attempts = await onRestore(request);
      restoreReplied = true;

      // Protect against stale async updates if dialog was reset or re-executed
      if (executionToken !== activeExecutionTokenRef.current) return;

      const {
        finalAttempts,
        readbackFailure,
        readbackFailures,
        ranAutoVerify,
      } = await runAutoReadback(attempts, executionToken);

      if (executionToken !== activeExecutionTokenRef.current) return;

      updateRestoreResult(finalAttempts);
      updateReadbackErrors(readbackFailures);
      if (readbackFailure) {
        setRestoreError(readbackFailure);
      }
      const completeSelection =
        request.snapshotIds.length > 0 &&
        request.snapshotIds.every((id) =>
          finalAttempts.some(
            (attempt) =>
              attempt.snapshotId === id &&
              attempt.targetProviderId === request.targetProviderId,
          ),
        );
      // Only an unsettled row or a missing selection keeps the request alive
      // across closing. Settled failures disable reconfiguration in place but
      // let closing start a fresh import.
      updateHasActiveUnconfirmedWrite(
        hasUnconfirmedRestore(finalAttempts) || !completeSelection,
      );
      const pkgKey = `${request.packagePath}::${readResult.package.sessions
        .map((s) => s.snapshotId)
        .sort()
        .join(",")}`;
      if (
        completeSelection &&
        classifyRestoreResults(finalAttempts).isAllCleanSuccess
      ) {
        notifiedSuccessKeyRef.current = computeSuccessKey(
          pkgKey,
          finalAttempts,
        );
      }
      onImportSuccess?.(finalAttempts, {
        autoVerified: ranAutoVerify,
        completeSelection,
        packageKey: pkgKey,
        requestId: request.requestId,
      });
    } catch (err) {
      if (executionToken !== activeExecutionTokenRef.current) return;
      if (!restoreReplied && isPreClaimRestoreRejection(err)) {
        // Rejected before any receipt was claimed: nothing was written and
        // nothing needs reconciling. Keep the package, selection and fields
        // editable so the user fixes the cause in place.
        const isRetry = Boolean(retryRequest && previousResult);
        updateHasActiveUnconfirmedWrite(false);
        setRestoreError(preClaimRestoreFeedback(err, { isRetry }));
        if (isRetry && previousResult) {
          // The failed rows of the frozen request are still the authority;
          // keep them so the same request stays retryable.
          updateRestoreResult(previousResult);
        } else {
          updateRestoreResult(null);
          frozenRequestRef.current = null;
          setFrozenRequest(null);
          // The rejected action is finished; the next confirmation is a new one.
          bindingKeyRef.current = "";
          requestIdRef.current = "";
          if (parseMigrationError(err).code === "targetDirectoryNotFound") {
            setWorkspaceFocusRequest((count) => count + 1);
          }
        }
        return;
      }
      updateRestoreResult(null);
      updateHasActiveUnconfirmedWrite(true);
      setRestoreError(unresolvedRestoreFeedback(err));
    } finally {
      if (executionToken === activeExecutionTokenRef.current) {
        updateIsRestoring(false);
      }
    }
  };

  const handleReviewRestore = async () => {
    if (!onReviewRestore || isBusyNow()) return;
    updateReviewing(true);
    const token = activeExecutionTokenRef.current;
    try {
      const receipts = await onReviewRestore();
      if (token !== activeExecutionTokenRef.current) return;
      // Match the exact invocation, including the default-slot row a
      // defaultImport returns in place of a new claim. Unrelated/foreign rows
      // never unlock this selection.
      const frozen = frozenRequestRef.current;
      const currentRestoreResult = restoreResultRef.current;
      const answering = frozen
        ? receiptsForRestoreRequest(receipts, frozen)
        : [];
      const relevant = receipts.filter(
        (attempt) =>
          answering.includes(attempt) ||
          currentRestoreResult?.some(
            (previous) => previous.attemptId === attempt.attemptId,
          ),
      );
      const expectedProviderId =
        frozen?.targetProviderId ?? selectedTargetProviderId;
      const expectedSnapshotIds = frozen
        ? frozen.snapshotIds
        : currentRestoreResult
          ? currentRestoreResult.map((item) => item.snapshotId)
          : Array.from(selectedSnapshotIds);
      const complete =
        expectedSnapshotIds.length > 0 &&
        expectedSnapshotIds.every((id) =>
          relevant.some(
            (attempt) =>
              attempt.snapshotId === id &&
              attempt.targetProviderId === expectedProviderId,
          ),
        );
      const coversPreviousAttempts =
        frozen !== null ||
        !currentRestoreResult ||
        currentRestoreResult.every((previous) =>
          relevant.some((attempt) => attempt.attemptId === previous.attemptId),
        );
      if (!complete || !coversPreviousAttempts) {
        setRestoreError(
          unresolvedRestoreFeedback({ code: "reconciliationRequired" }),
        );
        updateHasActiveUnconfirmedWrite(true);
        return;
      }

      const { finalAttempts, readbackFailure, readbackFailures } =
        await runAutoReadback(relevant, token);
      if (token !== activeExecutionTokenRef.current) return;

      updateRestoreResult(finalAttempts);
      updateReadbackErrors(readbackFailures);
      setRestoreError(readbackFailure);
      const nextUnconfirmed = hasUnconfirmedRestore(finalAttempts);
      updateHasActiveUnconfirmedWrite(nextUnconfirmed);
      if (!nextUnconfirmed) {
        onReviewResolved?.(finalAttempts, frozenRequestRef.current?.requestId);
      }
      if (
        !readbackFailure &&
        classifyRestoreResults(finalAttempts).isAllCleanSuccess
      ) {
        const pkgKey = readResult
          ? `${packagePath.trim()}::${readResult.package.sessions
              .map((s) => s.snapshotId)
              .sort()
              .join(",")}`
          : undefined;
        const successKey = computeSuccessKey(pkgKey, finalAttempts);
        if (notifiedSuccessKeyRef.current !== successKey) {
          notifiedSuccessKeyRef.current = successKey;
          onImportSuccess?.(finalAttempts, {
            autoVerified: true,
            completeSelection: true,
            packageKey: pkgKey,
            requestId: frozenRequestRef.current?.requestId,
          });
        }
      }
    } catch (err) {
      if (token === activeExecutionTokenRef.current)
        setRestoreError(unresolvedRestoreFeedback(err));
    } finally {
      if (token === activeExecutionTokenRef.current) updateReviewing(false);
    }
  };

  const handleRetryReadback = async (attempt: RestoreAttempt) => {
    if (
      !onVerifyReadback ||
      isRestoringRef.current ||
      isAutoVerifyingRef.current ||
      reviewingRef.current ||
      verifyingAttemptIdsRef.current.has(attempt.attemptId)
    ) {
      return;
    }
    verifyingAttemptIdsRef.current.add(attempt.attemptId);
    setVerifyingAttemptIds(new Set(verifyingAttemptIdsRef.current));
    const token = activeExecutionTokenRef.current;
    try {
      const updated = await onVerifyReadback(attempt.attemptId);
      if (token !== activeExecutionTokenRef.current) return;
      const next = (restoreResultRef.current || []).map((previous) =>
        previous.attemptId === updated.attemptId ? updated : previous,
      );
      updateRestoreResult(next);
      // Each written card keeps its own readback error; one card passing
      // never hides the retry of another.
      const nextErrors = new Map(readbackErrorsRef.current);
      if (updated.stage === "nativeWritten" && updated.lastError) {
        nextErrors.set(updated.attemptId, readbackMismatchFeedback(updated));
      } else {
        nextErrors.delete(updated.attemptId);
      }
      for (const id of Array.from(nextErrors.keys())) {
        if (
          !next.some(
            (item) => item.attemptId === id && item.stage === "nativeWritten",
          )
        ) {
          nextErrors.delete(id);
        }
      }
      updateReadbackErrors(nextErrors);
      setRestoreError(firstReadbackFailure(next, nextErrors));
      const expectedProviderId =
        frozenRequestRef.current?.targetProviderId ?? selectedTargetProviderId;
      const expectedSnapshotIds = frozenRequestRef.current
        ? frozenRequestRef.current.snapshotIds
        : next.map((item) => item.snapshotId);
      const completeSelection =
        expectedSnapshotIds.length > 0 &&
        expectedSnapshotIds.every((id) =>
          next.some(
            (item) =>
              item.snapshotId === id &&
              item.targetProviderId === expectedProviderId,
          ),
        );
      const nextUnconfirmed = hasUnconfirmedRestore(next) || !completeSelection;
      updateHasActiveUnconfirmedWrite(nextUnconfirmed);
      if (!nextUnconfirmed) {
        onReviewResolved?.(next, frozenRequestRef.current?.requestId);
      }
      if (
        completeSelection &&
        classifyRestoreResults(next, {
          hasIncompleteSelection: !completeSelection,
        }).isAllCleanSuccess
      ) {
        const pkgKey = readResult
          ? `${packagePath.trim()}::${readResult.package.sessions
              .map((s) => s.snapshotId)
              .sort()
              .join(",")}`
          : undefined;
        const successKey = computeSuccessKey(pkgKey, next);
        if (notifiedSuccessKeyRef.current !== successKey) {
          notifiedSuccessKeyRef.current = successKey;
          onImportSuccess?.(next, {
            autoVerified: true,
            completeSelection: true,
            packageKey: pkgKey,
            requestId: frozenRequestRef.current?.requestId,
          });
        }
      }
    } catch (error) {
      if (token === activeExecutionTokenRef.current) {
        const feedback = readbackCallFeedback(attempt, error);
        const nextErrors = new Map(readbackErrorsRef.current);
        nextErrors.set(attempt.attemptId, feedback);
        updateReadbackErrors(nextErrors);
        setRestoreError(
          firstReadbackFailure(restoreResultRef.current || [], nextErrors) ??
            feedback,
        );
      }
    } finally {
      if (token === activeExecutionTokenRef.current) {
        verifyingAttemptIdsRef.current.delete(attempt.attemptId);
        setVerifyingAttemptIds(new Set(verifyingAttemptIdsRef.current));
      }
    }
  };

  const handleReset = () => {
    activeExecutionTokenRef.current++;
    readingRef.current = false;
    recentDropRef.current = null;
    setReadResult(null);
    updateRestoreResult(null);
    setReadError(null);
    setRestoreError(null);
    setPackagePath("");
    setIsDragOver(false);
    setConflictOption("defaultImport");
    setSelectedTargetProviderId("");
    setSelectedSnapshotIds(new Set());
    bindingKeyRef.current = "";
    requestIdRef.current = "";
    frozenRequestRef.current = null;
    notifiedSuccessKeyRef.current = null;
    verifyingAttemptIdsRef.current.clear();
    setVerifyingAttemptIds(new Set());
    setFrozenRequest(null);
    updateIsRestoring(false);
    updateIsAutoVerifying(false);
    setIsReading(false);
    updateHasActiveUnconfirmedWrite(false);
    updateReviewing(false);
    updateReadbackErrors(new Map());
    setWorkspaceFocusRequest(0);
  };

  // Safe dialog close: forbidden during active restore or verification request
  const handleSafeOpenChange = (next: boolean) => {
    if (isBusyNow()) return;
    if (!next && !hasActiveUnconfirmedWriteRef.current) handleReset();
    onOpenChange(next);
  };

  // Determine result banner presentation using shared classifier
  const expectedProviderId =
    frozenRequest?.targetProviderId ?? selectedTargetProviderId;
  const expectedSnapshotIds = frozenRequest
    ? frozenRequest.snapshotIds
    : restoreResult
      ? restoreResult.map((attempt) => attempt.snapshotId)
      : Array.from(selectedSnapshotIds);
  const hasIncompleteSelection = Boolean(
    restoreResult &&
      restoreResult.length > 0 &&
      !expectedSnapshotIds.every((id) =>
        restoreResult.some(
          (attempt) =>
            attempt.snapshotId === id &&
            attempt.targetProviderId === expectedProviderId,
        ),
      ),
  );
  const canRetry = restoreResult
    ? canRetryRestoreRequest(restoreResult, frozenRequest)
    : false;
  // A settled failure (same-request retry, a foreign default-slot row or part
  // of a mixed batch) is never resubmitted as a new batch from this view.
  const hasSettledFailure = Boolean(
    restoreResult?.some((attempt) => attempt.stage === "failed"),
  );
  const showsConfigureStep = Boolean(readResult && !restoreResult);
  const restoreErrorIsPreClaim = isPreClaimRestoreCode(restoreError?.code);
  const canRetryButtonEnabled =
    canRetry && !bindingLocked && probeSupport.supported;
  const classification = classifyRestoreResults(restoreResult, {
    hasIncompleteSelection,
    canRetryBatch: canRetryButtonEnabled,
  });

  const targetProviderLabel =
    PROVIDER_LABELS[selectedTargetProviderId] ?? selectedTargetProviderId;
  const targetOpenGuide = getProviderOpenGuide(selectedTargetProviderId);
  const canOpenSingleRestored = Boolean(
    classification.isAllCleanSuccess &&
      restoreResult &&
      restoreResult.length === 1 &&
      onOpenRestoredSession &&
      probeSupport.supported,
  );

  return (
    <Dialog
      open={open}
      originRef={originRef}
      dismissible={!isBusy}
      onEscapeKeyDown={(event) => {
        if (isBusyNow()) event.preventDefault();
      }}
      onOpenChange={handleSafeOpenChange}
      size="wide"
      title="导入跨设备会话包"
      description="拖入或选择 FyAgent 会话导出包，预览后一键恢复至目标软件并自动校验。"
      actions={
        restoreResult ? (
          <>
            <Button
              disabled={bindingLocked || hasSettledFailure}
              onClick={() => {
                clearAttemptContext();
              }}
            >
              重新配置
            </Button>
            {canRetry && (
              <Button
                disabled={!canRetryButtonEnabled}
                onClick={() => {
                  if (frozenRequestRef.current)
                    void handleExecuteRestore(frozenRequestRef.current);
                }}
              >
                {isAutoVerifying
                  ? "正在自动校验…"
                  : isRestoring
                    ? "正在写入…"
                    : "重试同一恢复"}
              </Button>
            )}
            {onReviewRestore && !classification.isAllCleanSuccess && (
              <Button
                disabled={isBusy}
                onClick={() => void handleReviewRestore()}
              >
                {reviewing ? "正在核对…" : "重新核对导入结果"}
              </Button>
            )}
            {canOpenSingleRestored && restoreResult?.[0] && (
              <Button
                disabled={isBusy}
                onClick={() => {
                  const restored = restoreResult[0];
                  handleSafeOpenChange(false);
                  void onOpenRestoredSession?.(restored.attemptId, {
                    providerId: restored.targetProviderId,
                    nativeSessionId: restored.targetNativeId,
                  });
                }}
              >
                <PlayIcon size={14} weight="fill" />
                <span>打开目标软件</span>
              </Button>
            )}
            <Button
              className="fy-control-button-primary"
              disabled={isBusy}
              onClick={() => {
                handleSafeOpenChange(false);
              }}
            >
              完成
            </Button>
          </>
        ) : !readResult ? (
          <>
            <Button
              disabled={isReading}
              onClick={() => handleSafeOpenChange(false)}
            >
              取消
            </Button>
            <Button
              className="fy-control-button-primary"
              disabled={isReading || !packagePath.trim()}
              onClick={() => void handleReadPackage()}
            >
              {isReading ? "正在解析…" : "解析会话包"}
            </Button>
          </>
        ) : (
          <>
            <Button
              disabled={bindingLocked}
              onClick={() => {
                clearAttemptContext();
                setReadResult(null);
              }}
            >
              上一步
            </Button>
            <Button
              className="fy-control-button-primary"
              disabled={
                bindingLocked ||
                !probeSupport.supported ||
                selectedSnapshotIds.size === 0 ||
                !targetWorkspace.trim()
              }
              onClick={() => void handleExecuteRestore()}
            >
              {isAutoVerifying
                ? "正在自动校验…"
                : isRestoring
                  ? "正在写入…"
                  : "确认恢复至目标软件"}
            </Button>
          </>
        )
      }
    >
      <div
        className="fy-import-dialog-body"
        id={`import-dialog-${dialogId}`}
        {...visibleFocus}
      >
        {readError && (
          <FailureFeedback
            feedback={readError}
            onEdit={() => packageInputRef.current?.focus()}
          />
        )}
        {restoreError && (
          <FailureFeedback
            feedback={restoreError}
            onEdit={
              !hasActiveUnconfirmedWrite && showsConfigureStep
                ? () => workspaceInputRef.current?.focus()
                : undefined
            }
            onReview={
              onReviewRestore && !restoreErrorIsPreClaim
                ? () => void handleReviewRestore()
                : undefined
            }
            reviewing={isBusy}
          />
        )}
        {/* 第一阶段：拖放或选择会话包 */}
        {!readResult && !restoreResult && (
          <div className="fy-import-step-read">
            <div
              className={`fy-import-dropzone${dragOverActive ? " is-drag-over" : ""}${isReading ? " is-reading" : ""}`}
              data-testid="import-package-dropzone"
              data-drag-over={dragOverActive ? "true" : "false"}
              onDragEnter={handleDropZoneDragEnter}
              onDragOver={handleDropZoneDragOver}
              onDragLeave={handleDropZoneDragLeave}
              onDrop={handleDropZoneDrop}
            >
              <div className="fy-import-dropzone-icon" aria-hidden="true">
                {isReading ? (
                  <Spinner label="正在识别会话包" />
                ) : (
                  <UploadSimpleIcon size={32} weight="duotone" />
                )}
              </div>
              <div className="fy-import-dropzone-title">
                {isReading
                  ? "正在自动识别并解析会话包…"
                  : dragOverActive
                    ? "松开鼠标，立即识别会话包"
                    : "将 FyAgent 会话包拖放到此处"}
              </div>
              <div className="fy-import-dropzone-subtitle">
                支持 .json / .fyagent-session 导出包，放手后自动识别预览
              </div>
              <div className="fy-import-dropzone-actions">
                <Button
                  type="button"
                  disabled={isReading}
                  onClick={() => void handlePickPackageFile()}
                >
                  <FolderOpenIcon size={16} />
                  <span>选择文件</span>
                </Button>
              </div>
            </div>

            <div className="fy-import-field-group">
              <label htmlFor="package-path-input" className="fy-field-label">
                迁移包文件 (.json)：
              </label>
              <input
                id="package-path-input"
                ref={packageInputRef}
                type="text"
                className="fy-input-text"
                placeholder="/path/to/session-package.json"
                value={packagePath}
                disabled={isReading}
                onChange={(e) => setPackagePath(e.target.value)}
              />
              <span className="fy-field-hint">
                支持 .json / .fyagent-session；也可直接粘贴 FyAgent
                导出的会话包路径后点击「解析会话包」。
              </span>
            </div>
          </div>
        )}

        {/* 第二阶段：展示包详情、选择目标软件、勾选快照、目录绑定与冲突处置 */}
        {readResult && !restoreResult && (
          <div className="fy-import-step-configure">
            {/* 包摘要信息卡片 */}
            <div className="fy-package-summary-card">
              <div className="fy-summary-header">
                <strong>会话包解析成功</strong>
                <span className="fy-summary-tag">
                  共 {readResult.package.sessions.length} 个会话快照
                </span>
              </div>
              <div className="fy-summary-details">
                <div>
                  导出方：{readResult.package.exporter.app} (
                  {readResult.package.exporter.platform})
                </div>
                <div>
                  包含来源：
                  {availableSourceProviders
                    .map((p) => PROVIDER_LABELS[p] ?? p)
                    .join("、")}
                </div>
                <div>
                  导出时间：
                  {new Date(readResult.package.exportedAt).toLocaleString()}
                </div>
              </div>
            </div>

            {/* 目标软件选择（严格与包内来源一一对应） */}
            <div className="fy-import-field-group">
              <label
                htmlFor="target-provider-select"
                className="fy-field-label"
              >
                恢复至目标软件（与包内来源一一对应）：
              </label>
              <select
                id="target-provider-select"
                className="fy-input-text"
                value={selectedTargetProviderId}
                disabled={bindingLocked}
                onChange={(e) => handleTargetProviderChange(e.target.value)}
              >
                {availableSourceProviders.map((pId) => (
                  <option key={pId} value={pId}>
                    {PROVIDER_LABELS[pId] ?? pId}
                  </option>
                ))}
              </select>
              <span className="fy-field-hint">
                为防止跨软件数据错配，恢复写入仅支持还原至与会话来源相同的客户端。
              </span>
            </div>

            {/* 本地探针验证门控横幅 */}
            {!probeSupport.supported ? (
              <div
                className="fy-duplicate-conflict-box"
                role={localProbes === null ? "status" : "alert"}
              >
                <div className="fy-conflict-header">
                  <WarningIcon size={18} weight="bold" />
                  <strong>
                    {localProbes === null
                      ? "正在核验目标软件"
                      : "目标软件不可用或未经验证"}
                  </strong>
                </div>
                <p className="fy-conflict-desc">
                  {probeSupport.reason ||
                    (hasActiveUnconfirmedWrite || isRestoring || isAutoVerifying
                      ? "当前客户端暂不可用，请先检查软件安装与运行状态。"
                      : "当前客户端未安装或版本不受支持，禁止执行写入恢复。")}
                </p>
                <p className="fy-conflict-desc">
                  {hasActiveUnconfirmedWrite || isRestoring || isAutoVerifying
                    ? localProbes === null
                      ? "正在检测目标软件状态；本轮导入结果待核对，请勿重复提交。"
                      : "当前无法连接目标软件，请先检查软件状态后再重新核对导入结果。"
                    : localProbes === null
                      ? "等待本次探测结果，尚未调用目标恢复。"
                      : "目标能力拒绝：未调用目标恢复，未写入目标会话。"}
                </p>
              </div>
            ) : (
              <div className="fy-no-overwrite-guarantee">
                <CheckCircleIcon
                  size={14}
                  weight="bold"
                  color="var(--fy-success-text)"
                />
                <span>
                  客户端就绪：
                  {targetProviderLabel}{" "}
                  已安装且支持恢复，写入后将自动校验本地历史。
                </span>
              </div>
            )}

            {/* 会话选择与摘要预览 */}
            <div className="fy-import-field-group">
              <label className="fy-field-label">
                选择要恢复的会话 (已选 {selectedSnapshotIds.size} /{" "}
                {candidateSessions.length})：
              </label>
              <div className="fy-pure-text-box" style={{ maxHeight: "150px" }}>
                {candidateSessions.map((session) => {
                  const isChecked = selectedSnapshotIds.has(session.snapshotId);
                  return (
                    <label
                      key={session.snapshotId}
                      style={{
                        display: "flex",
                        alignItems: "center",
                        gap: "8px",
                        padding: "4px 0",
                        cursor: bindingLocked ? "not-allowed" : "pointer",
                      }}
                    >
                      <Checkbox
                        checked={isChecked}
                        disabled={bindingLocked}
                        onChange={() =>
                          handleToggleSnapshot(session.snapshotId)
                        }
                      />
                      <span>
                        <strong>{session.title || "未命名会话"}</strong>{" "}
                        <span style={{ opacity: 0.7, fontSize: "11px" }}>
                          ({session.messages.length} 条消息
                          {session.workspaceLabel
                            ? ` · 标签: ${session.workspaceLabel}`
                            : ""}
                          )
                        </span>
                      </span>
                    </label>
                  );
                })}
              </div>
            </div>

            {/* 目标工作区目录选择 */}
            <div className="fy-import-field-group">
              <label
                htmlFor="target-workspace-input"
                className="fy-field-label"
              >
                绑定目标机器工作区目录：
              </label>
              <div className="fy-input-with-button">
                <input
                  id="target-workspace-input"
                  ref={workspaceInputRef}
                  type="text"
                  className="fy-input-text"
                  placeholder="/Users/username/work/project"
                  value={targetWorkspace}
                  disabled={bindingLocked}
                  onChange={(e) => setTargetWorkspace(e.target.value)}
                />
                <Button
                  type="button"
                  disabled={bindingLocked}
                  onClick={() => void handlePickFolder()}
                >
                  <FolderOpenIcon size={16} />
                  <span>选择目录</span>
                </Button>
              </div>
              <span className="fy-field-hint">
                跨设备迁移时路径往往不同。请选择当前电脑上对应的实际工程文件夹。
              </span>
            </div>

            {/* 重复冲突处置（无覆盖选项） */}
            <div className="fy-conflict-section">
              <div className="fy-conflict-title">
                <span>重复冲突处置策略：</span>
              </div>

              <div
                className="fy-conflict-radio-group"
                role="radiogroup"
                aria-label="冲突策略"
              >
                <label
                  className={`fy-conflict-option ${conflictOption === "defaultImport" ? "selected" : ""}`}
                >
                  <input
                    type="radio"
                    name="conflict-policy"
                    value="defaultImport"
                    disabled={bindingLocked}
                    checked={conflictOption === "defaultImport"}
                    onChange={() => setConflictOption("defaultImport")}
                  />
                  <div className="fy-option-content">
                    <strong>
                      默认策略：沿用已有恢复记录，不重复写入 (推荐)
                    </strong>
                    <p>
                      如果目标本地已恢复过该会话，不进行重复写入，保护已有记录。
                    </p>
                  </div>
                </label>

                <label
                  className={`fy-conflict-option ${conflictOption === "saveAsNewCopy" ? "selected" : ""}`}
                >
                  <input
                    type="radio"
                    name="conflict-policy"
                    value="saveAsNewCopy"
                    disabled={bindingLocked}
                    checked={conflictOption === "saveAsNewCopy"}
                    onChange={() => setConflictOption("saveAsNewCopy")}
                  />
                  <div className="fy-option-content">
                    <strong>另存为新副本：作为新会话独立保存</strong>
                    <p>
                      分配全新的本地独立会话 ID 并完整写入，不修改已有会话内容。
                    </p>
                  </div>
                </label>
              </div>

              <div className="fy-no-overwrite-guarantee">
                <CheckCircleIcon
                  size={14}
                  weight="bold"
                  color="var(--fy-success-text)"
                />
                <span>
                  安全保证：系统绝不提供“覆盖（Overwrite）”选项，杜绝误操作导致本地历史会话被篡改。
                </span>
              </div>
            </div>
          </div>
        )}

        {/* 第三阶段：恢复结果与下一步指引 */}
        {restoreResult && (
          <div className="fy-import-step-result">
            <div className={`fy-result-banner ${classification.bannerTone}`}>
              {classification.bannerTone === "success" ? (
                <CheckCircleIcon size={24} weight="fill" />
              ) : classification.bannerTone === "error" ? (
                <XCircleIcon size={24} weight="fill" />
              ) : (
                <WarningIcon size={24} weight="fill" />
              )}
              <div>
                <strong>
                  {classification.isAllCleanSuccess
                    ? `已恢复到 ${targetProviderLabel}`
                    : classification.summaryTitle}
                </strong>
                <p>
                  {classification.isAllCleanSuccess
                    ? `已将 ${restoreResult.length} 个会话恢复至 ${targetProviderLabel} 本地历史。${targetOpenGuide.nextStepHint}`
                    : classification.summaryDescription}
                </p>
              </div>
            </div>
            {canRetry && !probeSupport.supported && (
              <p role="status">{probeSupport.reason}</p>
            )}

            <div className="fy-result-attempts-list">
              {restoreResult.map((attempt) => {
                const providerLabel =
                  PROVIDER_LABELS[attempt.targetProviderId] ??
                  attempt.targetProviderId;
                const stageLabel =
                  RESTORE_STAGE_LABELS[attempt.stage] ?? attempt.stage;
                const cardReadbackError =
                  attempt.stage === "nativeWritten"
                    ? (readbackErrors.get(attempt.attemptId)?.message ?? null)
                    : null;
                const attemptError =
                  cardReadbackError ??
                  (attempt.lastError
                    ? parseMigrationError(attempt.lastError).message
                    : null);
                const isCardVerifying = verifyingAttemptIds.has(
                  attempt.attemptId,
                );
                const feedback = restoreAttemptFeedback(attempt);
                const isVerified =
                  attempt.stage === "nativeReadbackVerified" ||
                  attempt.stage === "targetOpened" ||
                  attempt.stage === "restartReadbackVerified" ||
                  attempt.stage === "nextTurnRequestVerified" ||
                  attempt.stage === "nextTurnReplyVerified";

                return (
                  <div
                    className="fy-result-attempt-card"
                    key={attempt.attemptId}
                  >
                    <div className="fy-attempt-header">
                      <span className="fy-session-item-provider-tag">
                        {providerLabel}
                      </span>
                      <span className="fy-attempt-stage-pill">
                        {isVerified ? `已恢复到 ${providerLabel}` : stageLabel}
                      </span>
                    </div>
                    <div className="fy-attempt-meta">
                      <div>工作区: {attempt.targetWorkspace || "默认"}</div>
                      {isVerified ? (
                        <>
                          <div>{feedback.writeSummary}</div>
                          {!classification.isAllCleanSuccess && (
                            <div>
                              下一步：
                              {
                                getProviderOpenGuide(attempt.targetProviderId)
                                  .nextStepHint
                              }
                            </div>
                          )}
                        </>
                      ) : (
                        <>
                          <div>阶段：{feedback.phase}</div>
                          <div>{feedback.writeSummary}</div>
                          <div>{feedback.nextStep}</div>
                        </>
                      )}
                      {attemptError && (
                        <div style={{ color: "var(--fy-danger-text)" }}>
                          失败原因: {attemptError}
                        </div>
                      )}
                      {attempt.stage === "nativeWritten" &&
                        onVerifyReadback && (
                          <Button
                            disabled={
                              isCardVerifying ||
                              reviewing ||
                              isRestoring ||
                              isAutoVerifying
                            }
                            onClick={() => void handleRetryReadback(attempt)}
                          >
                            {isCardVerifying ? "正在校验…" : "重新校验"}
                          </Button>
                        )}
                      <SessionEvidenceDetails attempt={attempt} />
                    </div>
                  </div>
                );
              })}
            </div>
          </div>
        )}
      </div>
    </Dialog>
  );
}
