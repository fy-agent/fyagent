import { useState, useEffect, useRef } from "react";
import { CheckCircleIcon } from "@phosphor-icons/react/dist/csr/CheckCircle";
import { CopyIcon } from "@phosphor-icons/react/dist/csr/Copy";
import { DownloadSimpleIcon } from "@phosphor-icons/react/dist/csr/DownloadSimple";
import { FolderOpenIcon } from "@phosphor-icons/react/dist/csr/FolderOpen";
import { WarningIcon } from "@phosphor-icons/react/dist/csr/Warning";
import { Spinner } from "../../../shared/ui/primitives";

import { Dialog } from "../../../shared/ui/Dialog";
import { Button } from "../../../shared/ui/Button";
import type { DialogOriginRef } from "../../../shared/ui/dialogOrigin";
import { FailureFeedback } from "./FailureFeedback";
import { SessionEvidenceDetails } from "./SessionEvidenceDetails";
import {
  readFailureFeedback,
  type SessionFailureFeedback,
} from "../failure-feedback";
import {
  buildPureTextPreview,
  canExportSession,
  getParentDirectory,
  getSessionExtractionCompatibility,
  parseMigrationError,
  PROVIDER_LABELS,
  type MigratableSession,
  type SessionPackageExportResult,
} from "../../../shared/features/session-migration";

export interface ExportTargetItem {
  providerId: string;
  sourcePath: string;
  sessionId: string;
  title?: string;
}

export interface ExportPreviewDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  targets: ExportTargetItem[];
  onPreviewSession: (
    providerId: string,
    sourcePath: string,
  ) => Promise<MigratableSession>;
  onExport: (
    items: Array<{ providerId: string; sourcePath: string }>,
    targetPath: string,
  ) => Promise<SessionPackageExportResult>;
  onPickExportPath: (defaultName: string) => Promise<string | null>;
  defaultExportDir?: string;
  originRef: DialogOriginRef | undefined;
}

function joinExportPath(directory: string, fileName: string): string {
  const trimmed = directory.trim();
  if (!trimmed) return fileName;
  if (trimmed.endsWith("/") || trimmed.endsWith("\\")) {
    return `${trimmed}${fileName}`;
  }
  const sep = trimmed.includes("\\") ? "\\" : "/";
  return `${trimmed}${sep}${fileName}`;
}

function formatByteSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function ExportPreviewDialog({
  open,
  onOpenChange,
  targets,
  onPreviewSession,
  onExport,
  onPickExportPath,
  defaultExportDir,
  originRef,
}: ExportPreviewDialogProps) {
  const [loadingState, setLoadingState] = useState<
    "loading" | "error" | "ready"
  >("loading");
  const [progressText, setProgressText] = useState("正在读取与校验…");
  const [previewedSessions, setPreviewedSessions] = useState<
    MigratableSession[]
  >([]);
  const [blockedItems, setBlockedItems] = useState<
    Array<{ target: ExportTargetItem; reason: string }>
  >([]);
  const [loadErrors, setLoadErrors] = useState<
    Array<{ target: ExportTargetItem; error: SessionFailureFeedback }>
  >([]);

  const [targetPath, setTargetPath] = useState("");
  const [isExporting, setIsExporting] = useState(false);
  const [exportError, setExportError] = useState<SessionFailureFeedback | null>(
    null,
  );
  const [exportResult, setExportResult] =
    useState<SessionPackageExportResult | null>(null);
  const [copiedKind, setCopiedKind] = useState<"file" | "dir" | null>(null);
  const targetInputRef = useRef<HTMLInputElement>(null);
  const [validationRetry, setValidationRetry] = useState(0);

  const [validatedFn, setValidatedFn] = useState<
    typeof onPreviewSession | null
  >(null);
  const [validatedTargets, setValidatedTargets] = useState<
    ExportTargetItem[] | null
  >(null);

  const isRevalidating =
    validatedFn !== onPreviewSession || validatedTargets !== targets;
  const effectiveLoadingState = isRevalidating ? "loading" : loadingState;

  useEffect(() => {
    if (!copiedKind) return;
    const timer = window.setTimeout(() => setCopiedKind(null), 1800);
    return () => window.clearTimeout(timer);
  }, [copiedKind]);

  // Load and strictly validate all frozen targets upon mount/targets change
  useEffect(() => {
    if (!open || targets.length === 0) return;

    let cancelled = false;

    const runValidation = async () => {
      setProgressText(`正在读取与校验 (1/${targets.length})…`);
      setLoadingState("loading");
      setBlockedItems([]);
      setLoadErrors([]);
      setPreviewedSessions([]);
      setExportResult(null);

      const loaded: MigratableSession[] = [];
      const blocked: Array<{ target: ExportTargetItem; reason: string }> = [];
      const errors: Array<{
        target: ExportTargetItem;
        error: SessionFailureFeedback;
      }> = [];

      for (let i = 0; i < targets.length; i++) {
        if (cancelled) return;
        const target = targets[i];
        setProgressText(`正在读取与校验 (${i + 1}/${targets.length})…`);

        try {
          const migratable = await onPreviewSession(
            target.providerId,
            target.sourcePath,
          );
          const check = canExportSession(migratable);
          if (!check.allowed) {
            blocked.push({
              target,
              reason: check.reason || "会话内容为空或格式不完整",
            });
          } else {
            loaded.push(migratable);
          }
        } catch (err) {
          errors.push({
            target,
            error: readFailureFeedback(err, "extraction"),
          });
        }
      }

      if (cancelled) return;

      setValidatedFn(() => onPreviewSession);
      setValidatedTargets(targets);

      if (blocked.length > 0 || errors.length > 0) {
        setBlockedItems(blocked);
        setLoadErrors(errors);
        setLoadingState("error");
      } else {
        setPreviewedSessions(loaded);
        setLoadingState("ready");
      }
    };

    void runValidation();
    return () => {
      cancelled = true;
    };
  }, [open, targets, onPreviewSession, validationRetry]);

  if (targets.length === 0) return null;

  const dateStr = new Date().toISOString().slice(0, 10);
  const defaultFileName =
    targets.length > 1
      ? `fyagent-sessions-batch-${dateStr}.json`
      : `fyagent-session-${targets[0].providerId}-${dateStr}.json`;

  const handlePickExportPath = async () => {
    if (isExporting) return;
    try {
      const chosen = await onPickExportPath(defaultFileName);
      if (chosen) {
        setTargetPath(chosen);
        setExportError(null);
      }
    } catch (err) {
      setExportError(readFailureFeedback(err, "selection"));
    }
  };

  const handleConfirmExport = async () => {
    if (!targetPath.trim() || isExporting || effectiveLoadingState !== "ready")
      return;
    setExportError(null);
    setIsExporting(true);
    try {
      const exportPayload = targets.map((t) => ({
        providerId: t.providerId,
        sourcePath: t.sourcePath,
      }));
      const result = await onExport(exportPayload, targetPath.trim());
      setExportResult(result);
    } catch (err) {
      const parsed = parseMigrationError(err);
      setExportError({
        phase: "迁移包文件保存",
        message: parsed.message,
        writeSummary: "保存结果未确认；未调用目标恢复，未写入目标会话。",
        nextStep:
          "保存路径与选择已保留。核对该位置的迁移包，修正保存位置后继续。",
      });
    } finally {
      setIsExporting(false);
    }
  };

  const handleCopyText = async (value: string, kind: "file" | "dir") => {
    try {
      await navigator.clipboard.writeText(value);
      setCopiedKind(kind);
    } catch {
      // Clipboard API may be unavailable in restricted contexts
    }
  };

  const totalMessages = previewedSessions.reduce(
    (sum, s) => sum + s.messages.length,
    0,
  );
  const totalOmittedTools = previewedSessions.reduce(
    (sum, s) => sum + s.extraction.omitted.toolEvents,
    0,
  );
  const totalOmittedReasoning = previewedSessions.reduce(
    (sum, s) => sum + s.extraction.omitted.reasoningBlocks,
    0,
  );
  const tolerantSessions = previewedSessions.filter(
    (session) => getSessionExtractionCompatibility(session).mode === "tolerant",
  );
  const singleTolerantCompat =
    tolerantSessions.length === 1
      ? getSessionExtractionCompatibility(tolerantSessions[0])
      : undefined;

  const samplePreview =
    previewedSessions.length > 0
      ? buildPureTextPreview(previewedSessions[0])
      : "";

  const exportDir = exportResult ? getParentDirectory(exportResult.path) : "";

  return (
    <Dialog
      open={open}
      originRef={originRef}
      onOpenChange={(next) => {
        if (!isExporting) onOpenChange(next);
      }}
      size="wide"
      title={
        exportResult
          ? "会话包导出完成"
          : effectiveLoadingState === "error"
            ? "导出内容未通过格式或完整性校验"
            : targets.length > 1
              ? `批量导出迁移包 (${targets.length} 个会话)`
              : "导出迁移包 (纯文本 Q&A 问答)"
      }
      description={
        exportResult
          ? "已将所选会话打包保存至下方路径，复制到目标设备后拖入「导入会话包」即可恢复。"
          : effectiveLoadingState === "error"
            ? "部分所选会话存在格式不完整、答复尚未结束或读取失败等问题，暂无法整包导出。"
            : "已自动定位本机会话源文件。仅导出用户提问与最终答复原文，剔除工具日志与思考过程。"
      }
      actions={
        exportResult ? (
          <Button
            className="fy-control-button-primary"
            onClick={() => onOpenChange(false)}
          >
            完成
          </Button>
        ) : effectiveLoadingState === "error" ? (
          <>
            <Button onClick={() => onOpenChange(false)}>关闭</Button>
            <Button
              onClick={() => setValidationRetry((current) => current + 1)}
            >
              重新读取与提取
            </Button>
          </>
        ) : (
          <>
            <Button disabled={isExporting} onClick={() => onOpenChange(false)}>
              取消
            </Button>
            <Button
              className="fy-control-button-primary"
              disabled={
                effectiveLoadingState !== "ready" ||
                isExporting ||
                !targetPath.trim()
              }
              onClick={() => void handleConfirmExport()}
            >
              <DownloadSimpleIcon size={14} weight="bold" />
              <span>{isExporting ? "正在导出…" : "确认导出迁移包"}</span>
            </Button>
          </>
        )
      }
    >
      <div className="fy-export-preview-body">
        {exportError && (
          <FailureFeedback
            feedback={exportError}
            onEdit={() => targetInputRef.current?.focus()}
          />
        )}

        {/* 状态 0：导出完成提示与保存位置 */}
        {exportResult && (
          <div className="fy-export-success-card" role="status">
            <div className="fy-export-success-header">
              <CheckCircleIcon
                size={24}
                weight="fill"
                color="var(--fy-brand-cyan)"
              />
              <div>
                <strong>
                  已成功导出 {exportResult.sessionCount} 个会话（
                  {formatByteSize(exportResult.byteLen)}）
                </strong>
                <div className="fy-field-hint">
                  无需手动寻找底层日志；将下方导出的文件带到新设备并拖入导入窗口即可恢复。
                </div>
              </div>
            </div>

            <div className="fy-export-location-rows">
              <div className="fy-export-location-row">
                <span className="fy-field-label">导出文件：</span>
                <code className="fy-workspace-path">{exportResult.path}</code>
                <Button
                  type="button"
                  onClick={() => void handleCopyText(exportResult.path, "file")}
                >
                  <CopyIcon size={14} />
                  <span>
                    {copiedKind === "file" ? "已复制路径" : "复制文件路径"}
                  </span>
                </Button>
              </div>

              <div className="fy-export-location-row">
                <span className="fy-field-label">所在目录：</span>
                <code className="fy-workspace-path">{exportDir}</code>
                <Button
                  type="button"
                  onClick={() => void handleCopyText(exportDir, "dir")}
                >
                  <FolderOpenIcon size={14} />
                  <span>
                    {copiedKind === "dir" ? "已复制目录" : "复制所在目录"}
                  </span>
                </Button>
              </div>
            </div>
          </div>
        )}

        {/* 状态 1：加载全量预览 */}
        {!exportResult && effectiveLoadingState === "loading" && (
          <div
            style={{
              padding: "36px 0",
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              gap: "12px",
            }}
          >
            <Spinner label={progressText} />
            <span style={{ fontSize: "14px", color: "var(--fy-text-primary)" }}>
              {progressText}
            </span>
            <span
              style={{ fontSize: "12px", color: "var(--fy-text-secondary)" }}
            >
              正在对选中的 {targets.length} 个会话逐项提取问答并校验格式完整性…
            </span>
          </div>
        )}

        {/* 状态 2：存在格式不完整、未决答复或读取失败内容 */}
        {!exportResult && effectiveLoadingState === "error" && (
          <div className="fy-export-blocked-alert" role="alert">
            <div className="fy-alert-header">
              <WarningIcon size={24} weight="fill" />
              <div className="fy-alert-title">
                导出内容未通过格式或完整性校验
              </div>
            </div>
            <div className="fy-alert-detail">
              以下会话存在答复未结束、格式不完整或源文件读取失败等问题，暂无法打包导出。请检查具体原因或排除后重试：
            </div>

            {blockedItems.length > 0 && (
              <div
                style={{
                  display: "flex",
                  flexDirection: "column",
                  gap: "6px",
                  marginTop: "8px",
                }}
              >
                <strong>内容校验未通过的会话：</strong>
                {blockedItems.map((b) => (
                  <div
                    key={b.target.sessionId}
                    className="fy-export-error-item"
                  >
                    • [
                    {PROVIDER_LABELS[b.target.providerId] ??
                      b.target.providerId}
                    ] {b.target.title || b.target.sessionId} — 原因: {b.reason}
                  </div>
                ))}
              </div>
            )}

            {loadErrors.length > 0 && (
              <div
                style={{
                  display: "flex",
                  flexDirection: "column",
                  gap: "6px",
                  marginTop: "8px",
                }}
              >
                <strong>未通过读取或提取的会话：</strong>
                {loadErrors.map((e) => (
                  <div
                    key={e.target.sessionId}
                    className="fy-export-error-item"
                  >
                    • [
                    {PROVIDER_LABELS[e.target.providerId] ??
                      e.target.providerId}
                    ] {e.target.title || e.target.sessionId} — {e.error.phase}:{" "}
                    {e.error.message}
                  </div>
                ))}
              </div>
            )}
            <div>
              未调用目标恢复，未写入目标会话。选择与保存路径已保留；检查来源后可重新读取与提取同一批会话。
            </div>
          </div>
        )}

        {/* 状态 3：全组预览与校验完全通过 */}
        {!exportResult && effectiveLoadingState === "ready" && (
          <>
            <div className="fy-export-stats-grid">
              <div className="fy-stat-card">
                <span className="fy-stat-label">导出快照数</span>
                <span className="fy-stat-value">
                  {previewedSessions.length} 个
                </span>
              </div>
              <div className="fy-stat-card">
                <span className="fy-stat-label">问答消息总数</span>
                <span className="fy-stat-value">{totalMessages} 条</span>
              </div>
              <div className="fy-stat-card">
                <span className="fy-stat-label">剔除工具事件</span>
                <span className="fy-stat-value">{totalOmittedTools} 条</span>
              </div>
              <div className="fy-stat-card">
                <span className="fy-stat-label">剔除思考过程</span>
                <span className="fy-stat-value">
                  {totalOmittedReasoning} 块
                </span>
              </div>
            </div>

            {tolerantSessions.length > 0 && (
              <div
                className="fy-field-hint"
                style={{
                  display: "flex",
                  alignItems: "center",
                  flexWrap: "wrap",
                  gap: "8px",
                  padding: "8px 10px",
                  borderRadius: "var(--fy-radius-compact)",
                  background: "var(--fy-surface-inset)",
                  border: "1px solid var(--fy-border)",
                }}
              >
                <span
                  className="fy-session-item-provider-tag"
                  style={{
                    color: "var(--fy-text-secondary)",
                    textTransform: "none",
                  }}
                >
                  {singleTolerantCompat?.badgeText ??
                    `兼容模式提取（${tolerantSessions.length} 个新版 CLI 会话）`}
                </span>
                <span>
                  {singleTolerantCompat?.detailHint ??
                    "部分所选 Codex 会话来自尚未全量回归的 CLI 版本，当前已按兼容规则提取问答原文；建议导出前确认预览内容。"}
                </span>
              </div>
            )}

            <div className="fy-export-field-group">
              <label htmlFor="export-path-input" className="fy-field-label">
                保存文件路径 (.json)：
              </label>
              <div className="fy-input-with-button">
                <input
                  id="export-path-input"
                  ref={targetInputRef}
                  type="text"
                  className="fy-input-text"
                  placeholder={`点击右侧「选择保存位置」，默认文件名：${defaultFileName}`}
                  value={targetPath}
                  disabled={isExporting}
                  onChange={(e) => setTargetPath(e.target.value)}
                />
                <Button
                  type="button"
                  disabled={isExporting}
                  onClick={() => void handlePickExportPath()}
                >
                  <FolderOpenIcon size={16} />
                  <span>选择保存位置</span>
                </Button>
              </div>
              <div className="fy-field-hint">
                已预设默认文件名 <code>{defaultFileName}</code>
                ；无需查找原软件数据目录，点击「选择保存位置」挑选桌面或下载目录即可保存。
                {defaultExportDir && !targetPath.trim() && (
                  <>
                    {" "}
                    <Button
                      type="button"
                      className="fy-control-button-subtle"
                      disabled={isExporting}
                      onClick={() => {
                        setTargetPath(
                          joinExportPath(defaultExportDir, defaultFileName),
                        );
                        setExportError(null);
                      }}
                    >
                      沿用上次导出目录（{defaultExportDir}）
                    </Button>
                  </>
                )}
              </div>
            </div>

            <div className="fy-export-field-group">
              <label className="fy-field-label">
                问答纯文本预览 (首个会话样例)：
              </label>
              <div className="fy-pure-text-box">{samplePreview}</div>
              {previewedSessions.map((session) => (
                <SessionEvidenceDetails
                  key={session.snapshotId}
                  preview={session}
                />
              ))}
            </div>
          </>
        )}
      </div>
    </Dialog>
  );
}
