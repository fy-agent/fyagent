import { useEffect, useId, useMemo, useRef, useState } from "react";

import { classNames } from "../../shared/design-system/classNames";
import { useReducedMotion } from "../../shared/ui/motion";
import "./persona-write-tree.css";

export interface WriteBranch {
  id: string;
  title: string;
  status:
    | "waiting"
    | "running"
    | "verified"
    | "failed"
    | "stopped"
    | "restored"
    | "uncertain";
  elapsedMs: number;
  steps: {
    label: string;
    status: "pending" | "active" | "done" | "error";
  }[];
  summary: string;
  paths: string[];
  verifiedPaths: string[];
}

export interface WriteTreeProps {
  branches: WriteBranch[];
  intent: string;
  phase: "running" | "stopping" | "verifying" | "finished";
  totalElapsedMs?: number;
  replayFrames?: () => ReplayFrame[];
  onStop: () => void;
  onRetry: () => void;
}

type VisualTone = "active" | "done" | "bad" | "quiet";
type GlyphKind =
  | "pencil"
  | "split"
  | "lens"
  | "paper"
  | "lines"
  | "saved"
  | "check"
  | "bad"
  | "retry"
  | "more"
  | "minus"
  | "spin"
  | "dot";

interface ReplayFrame {
  readonly phase: WriteTreeProps["phase"];
  readonly branches: WriteBranch[];
  readonly totalElapsedMs: number;
}

interface ReplaySession {
  readonly sourceKey: string;
  readonly frames: readonly ReplayFrame[];
  readonly index: number;
}

const AUTO_COLLAPSE_MS = 680;
const REPLAY_MIN_CADENCE_MS = 220;
const REPLAY_MAX_CADENCE_MS = 480;
const REPLAY_TARGET_TOTAL_MS = 6000;

function sanitizeMs(ms: number): number {
  return Number.isFinite(ms) && ms > 0 ? ms : 0;
}

function formatElapsedMs(ms: number): string {
  const safe = sanitizeMs(ms);
  if (safe === 0) return "0.0s";
  if (safe < 100) return `${Math.max(1, Math.round(safe))}ms`;
  return `${(safe / 1000).toFixed(1)}s`;
}

function computeTotalElapsedMs(branches: readonly WriteBranch[]): number {
  let maxMs = 0;
  for (const branch of branches) {
    const ms = sanitizeMs(branch.elapsedMs);
    if (ms > maxMs) maxMs = ms;
  }
  return maxMs;
}

function uniquePathsOf(branches: readonly WriteBranch[]): string[] {
  const seen = new Set<string>();
  const ordered: string[] = [];
  for (const branch of branches) {
    for (const rawPath of branch.paths) {
      const trimmed = rawPath.trim();
      if (!trimmed || seen.has(trimmed)) continue;
      seen.add(trimmed);
      ordered.push(trimmed);
    }
  }
  return ordered;
}

function countVerifiedPaths(branches: readonly WriteBranch[]): number {
  const verified = new Set<string>();
  for (const branch of branches) {
    if (!branch.verifiedPaths.length) continue;
    const branchPaths = new Set(branch.paths.map((path) => path.trim()));
    for (const rawPath of branch.verifiedPaths) {
      const trimmed = rawPath.trim();
      if (trimmed && branchPaths.has(trimmed)) {
        verified.add(trimmed);
      }
    }
  }
  return verified.size;
}

function branchVisualState(status: WriteBranch["status"]): VisualTone {
  switch (status) {
    case "running":
      return "active";
    case "verified":
      return "done";
    case "failed":
    case "uncertain":
      return "bad";
    case "waiting":
    case "stopped":
    case "restored":
      return "quiet";
  }
}

function branchHeadIcon(status: WriteBranch["status"]): GlyphKind {
  switch (status) {
    case "waiting":
      return "dot";
    case "running":
      return "spin";
    case "verified":
      return "saved";
    case "failed":
    case "uncertain":
      return "bad";
    case "stopped":
      return "minus";
    case "restored":
      return "retry";
  }
}

function branchResultIcon(status: WriteBranch["status"]): GlyphKind {
  switch (status) {
    case "verified":
      return "saved";
    case "failed":
    case "uncertain":
      return "bad";
    case "restored":
      return "retry";
    case "stopped":
    case "waiting":
    case "running":
      return "minus";
  }
}

function defaultBranchSummary(status: WriteBranch["status"]): string {
  switch (status) {
    case "verified":
      return "已写入并核对";
    case "failed":
      return "此处未能写入";
    case "stopped":
      return "已停止，未写入";
    case "restored":
      return "已恢复原状";
    case "uncertain":
      return "结果待核对";
    case "waiting":
    case "running":
      return "";
  }
}

function isTerminalBranchStatus(status: WriteBranch["status"]): boolean {
  return (
    status === "verified" ||
    status === "failed" ||
    status === "stopped" ||
    status === "restored" ||
    status === "uncertain"
  );
}

function stepIcon(step: WriteBranch["steps"][number]): GlyphKind {
  switch (step.status) {
    case "error":
      return "bad";
    case "pending":
      return "dot";
    case "active":
      return step.label.includes("核对") || step.label.includes("读取")
        ? "lens"
        : "paper";
    case "done":
      return step.label.includes("核对") || step.label.includes("读取")
        ? "lines"
        : "paper";
  }
}

function buildSourceKey(
  branches: readonly WriteBranch[],
  intent: string,
): string {
  return JSON.stringify([
    intent,
    branches.map((branch) => [
      branch.id,
      branch.status,
      sanitizeMs(branch.elapsedMs),
      branch.summary,
      branch.steps.map((step) => [step.label, step.status]),
      branch.paths,
      branch.verifiedPaths,
    ]),
  ]);
}

function canReplayBranches(branches: readonly WriteBranch[]): boolean {
  if (branches.length === 0) return false;
  return branches.some(
    (branch) =>
      isTerminalBranchStatus(branch.status) ||
      branch.steps.some((step) => step.status !== "pending"),
  );
}

function cloneBranch(branch: WriteBranch): WriteBranch {
  return {
    ...branch,
    steps: branch.steps.map((step) => ({ ...step })),
    paths: [...branch.paths],
    verifiedPaths: [...branch.verifiedPaths],
  };
}

function buildReplayFrames(branches: readonly WriteBranch[]): ReplayFrame[] {
  const recordedStepsByBranch = branches.map((branch) =>
    branch.steps.filter((step) => step.status !== "pending"),
  );
  const working: WriteBranch[] = branches.map((branch) => ({
    id: branch.id,
    title: branch.title,
    status: "waiting",
    elapsedMs: 0,
    steps: [],
    summary: "",
    paths: [...branch.paths],
    verifiedPaths: [],
  }));

  const frames: ReplayFrame[] = [
    {
      phase: "running",
      branches: working.map(cloneBranch),
      totalElapsedMs: 0,
    },
  ];

  // Branches unfold along blue tree lines one by one.
  for (let index = 0; index < branches.length; index += 1) {
    const source = branches[index];
    const hasProgress =
      source.status !== "waiting" || recordedStepsByBranch[index].length > 0;
    if (!hasProgress) continue;
    working[index] = {
      ...working[index],
      status: "running",
    };
    frames.push({
      phase: "running",
      branches: working.map(cloneBranch),
      totalElapsedMs: computeTotalElapsedMs(working),
    });
  }

  // Replay only steps that actually ran, settling each branch at its recorded outcome and duration.
  const maxStepCount = Math.max(
    0,
    ...recordedStepsByBranch.map((steps) => steps.length),
  );
  const settled = new Set<number>();

  for (let stepIndex = 0; stepIndex < maxStepCount; stepIndex += 1) {
    for (let branchIndex = 0; branchIndex < branches.length; branchIndex += 1) {
      const source = branches[branchIndex];
      const recordedSteps = recordedStepsByBranch[branchIndex];
      if (stepIndex >= recordedSteps.length) continue;

      const visibleSteps = recordedSteps
        .slice(0, stepIndex + 1)
        .map((step, currentIdx) => {
          if (step.status === "error") {
            return { label: step.label, status: "error" as const };
          }
          if (currentIdx < stepIndex) {
            return { label: step.label, status: "done" as const };
          }
          return {
            label: step.label,
            status:
              stepIndex === recordedSteps.length - 1 &&
              isTerminalBranchStatus(source.status)
                ? ("done" as const)
                : ("active" as const),
          };
        });

      const isLastRecordedStep = stepIndex === recordedSteps.length - 1;
      if (isLastRecordedStep && isTerminalBranchStatus(source.status)) {
        settled.add(branchIndex);
        working[branchIndex] = {
          ...working[branchIndex],
          status: source.status,
          elapsedMs: sanitizeMs(source.elapsedMs),
          steps: visibleSteps,
          summary: source.summary,
          verifiedPaths: source.verifiedPaths,
        };
      } else {
        working[branchIndex] = {
          ...working[branchIndex],
          status: "running",
          steps: visibleSteps,
        };
      }

      frames.push({
        phase: "running",
        branches: working.map(cloneBranch),
        totalElapsedMs: computeTotalElapsedMs(working),
      });
    }
  }

  // Settle any remaining terminal branches that had zero recorded steps.
  for (let branchIndex = 0; branchIndex < branches.length; branchIndex += 1) {
    if (settled.has(branchIndex)) continue;
    const source = branches[branchIndex];
    if (!isTerminalBranchStatus(source.status)) continue;
    working[branchIndex] = {
      ...working[branchIndex],
      status: source.status,
      elapsedMs: sanitizeMs(source.elapsedMs),
      summary: source.summary,
      verifiedPaths: source.verifiedPaths,
    };
    frames.push({
      phase: "running",
      branches: working.map(cloneBranch),
      totalElapsedMs: computeTotalElapsedMs(working),
    });
  }

  const allVerified =
    branches.length > 0 &&
    branches.every((branch) => branch.status === "verified");
  if (allVerified) {
    frames.push({
      phase: "verifying",
      branches: working.map(cloneBranch),
      totalElapsedMs: computeTotalElapsedMs(branches),
    });
  }

  frames.push({
    phase: "finished",
    branches: working.map(cloneBranch),
    totalElapsedMs: computeTotalElapsedMs(branches),
  });

  return frames;
}

function replayStepCadenceMs(
  frameCount: number,
  reducedMotion: boolean,
): number {
  if (reducedMotion) return REPLAY_MIN_CADENCE_MS;
  const scaled = Math.floor(
    REPLAY_TARGET_TOTAL_MS / Math.max(1, frameCount - 1),
  );
  return Math.min(
    REPLAY_MAX_CADENCE_MS,
    Math.max(REPLAY_MIN_CADENCE_MS, scaled),
  );
}

interface BatchPresentation {
  readonly badgeLabel: string;
  readonly badgeTone: VisualTone;
  readonly badgeIcon: GlyphKind;
  readonly showAnswer: boolean;
  readonly answerTitle: string;
  readonly answerTone: VisualTone;
  readonly answerIcon: GlyphKind;
  readonly answerPoints: readonly string[];
  readonly hideCountsForUncertainty: boolean;
  readonly needsRetry: boolean;
}

function deriveBatchPresentation(
  phase: WriteTreeProps["phase"],
  branches: readonly WriteBranch[],
  uniquePathCount: number,
  isReplayFinished: boolean,
): BatchPresentation {
  const total = branches.length;
  let runningCount = 0;
  let verifiedCount = 0;
  let failedCount = 0;
  let stoppedCount = 0;
  let restoredCount = 0;
  let uncertainCount = 0;

  for (const branch of branches) {
    switch (branch.status) {
      case "running":
        runningCount += 1;
        break;
      case "verified":
        verifiedCount += 1;
        break;
      case "failed":
        failedCount += 1;
        break;
      case "stopped":
        stoppedCount += 1;
        break;
      case "restored":
        restoredCount += 1;
        break;
      case "uncertain":
        uncertainCount += 1;
        break;
      case "waiting":
        break;
    }
  }

  if (phase === "running") {
    const label =
      runningCount > 0
        ? `${runningCount} 项处理中`
        : verifiedCount > 0 && total > verifiedCount
          ? `已完成 ${verifiedCount}/${total}`
          : "准备中";
    return {
      badgeLabel: label,
      badgeTone: "active",
      badgeIcon: "dot",
      showAnswer: false,
      answerTitle: "",
      answerTone: "active",
      answerIcon: "spin",
      answerPoints: [],
      hideCountsForUncertainty: false,
      needsRetry: false,
    };
  }

  if (phase === "stopping") {
    return {
      badgeLabel: "正在停止",
      badgeTone: "quiet",
      badgeIcon: "dot",
      showAnswer: true,
      answerTitle: "正在停止并恢复未完成的改动",
      answerTone: "quiet",
      answerIcon: "spin",
      answerPoints: [],
      hideCountsForUncertainty: false,
      needsRetry: false,
    };
  }

  if (phase === "verifying") {
    return {
      badgeLabel: "最后核对",
      badgeTone: "active",
      badgeIcon: "dot",
      showAnswer: true,
      answerTitle: "正在核对全部文件",
      answerTone: "active",
      answerIcon: "spin",
      answerPoints: [],
      hideCountsForUncertainty: false,
      needsRetry: false,
    };
  }

  // phase === "finished"
  if (uncertainCount > 0) {
    return {
      badgeLabel: "写入结果待核对",
      badgeTone: "bad",
      badgeIcon: "bad",
      showAnswer: true,
      answerTitle: "写入结果待核对",
      answerTone: "bad",
      answerIcon: "bad",
      answerPoints: [
        `有 ${uncertainCount} 项结果暂不能核实，请展开上方条目核对目标文件后再重新预览。`,
      ],
      hideCountsForUncertainty: true,
      needsRetry: true,
    };
  }

  if (failedCount > 0) {
    const detailPoint =
      restoredCount > 0
        ? `有 ${failedCount} 项未能写入，其余 ${restoredCount} 项已恢复原状。请查看上方红色提示并重新预览。`
        : verifiedCount > 0
          ? `有 ${failedCount} 项未能写入，${verifiedCount} 项已核对。请查看上方红色提示并重新预览。`
          : `有 ${failedCount} 项未能写入，请查看上方红色提示并重新预览。`;
    return {
      badgeLabel: "写入未完成",
      badgeTone: "bad",
      badgeIcon: "bad",
      showAnswer: true,
      answerTitle: "写入未完成",
      answerTone: "bad",
      answerIcon: "bad",
      answerPoints: [detailPoint],
      hideCountsForUncertainty: false,
      needsRetry: true,
    };
  }

  if (restoredCount > 0) {
    return {
      badgeLabel: "已恢复原状",
      badgeTone: "quiet",
      badgeIcon: "retry",
      showAnswer: true,
      answerTitle: "已停止并恢复原状",
      answerTone: "quiet",
      answerIcon: "retry",
      answerPoints: ["已恢复本次改动，原有配置保持不变。"],
      hideCountsForUncertainty: false,
      needsRetry: true,
    };
  }

  if (stoppedCount > 0) {
    return {
      badgeLabel: "已停止",
      badgeTone: "quiet",
      badgeIcon: "minus",
      showAnswer: true,
      answerTitle: "已停止",
      answerTone: "quiet",
      answerIcon: "minus",
      answerPoints: ["本次写入已停止，未完成条目没有改动配置文件。"],
      hideCountsForUncertainty: false,
      needsRetry: true,
    };
  }

  if (total > 0 && verifiedCount === total) {
    const points: string[] = [];
    if (uniquePathCount > 0) {
      points.push(
        `共涉及 ${uniquePathCount} 个配置文件，展开任意条目可查看具体路径与步骤。`,
      );
    }
    points.push("新开一个会话，看看助手是否按你的要求回答。");
    return {
      badgeLabel: isReplayFinished ? "回放完成" : "已完成",
      badgeTone: "done",
      badgeIcon: "check",
      showAnswer: true,
      answerTitle: `${verifiedCount} 项配置已核对`,
      answerTone: "done",
      answerIcon: "saved",
      answerPoints: points,
      hideCountsForUncertainty: false,
      needsRetry: false,
    };
  }

  return {
    badgeLabel: "未写入",
    badgeTone: "quiet",
    badgeIcon: "minus",
    showAnswer: true,
    answerTitle: "未写入配置文件",
    answerTone: "quiet",
    answerIcon: "minus",
    answerPoints: ["本次没有待处理的条目，可返回重新预览。"],
    hideCountsForUncertainty: false,
    needsRetry: true,
  };
}

function Glyph({ kind, size = 15 }: { kind: GlyphKind; size?: number }) {
  if (kind === "spin") {
    return <span aria-hidden="true" className="fw-spin" />;
  }
  if (kind === "dot") {
    return <span aria-hidden="true" className="fw-dot" />;
  }

  return (
    <svg
      aria-hidden="true"
      focusable="false"
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={2}
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      {kind === "pencil" && (
        <path d="M3 5h10M3 10h6M3 15h3M17 6l3 3M10 19l.8-3.9L18.4 7.5a2.1 2.1 0 0 1 3 3l-7.6 7.6z" />
      )}
      {kind === "split" && <path d="M4 11V5h6M4 5l9 9v5M14 5h6v6M20 5l-4 4" />}
      {kind === "lens" && (
        <>
          <circle cx="10" cy="10" r="6" />
          <path d="m14.5 14.5 6 6" />
        </>
      )}
      {kind === "paper" && (
        <>
          <rect
            x="3"
            y="3"
            width="18"
            height="18"
            rx="2"
            fill="currentColor"
            stroke="none"
          />
          <path stroke="var(--paper)" d="M7.5 8h9m-9 4h9m-9 4h5" />
        </>
      )}
      {kind === "lines" && <path d="M3 6h18M3 12h11M3 18h6m4-1 2 2 6-7" />}
      {kind === "saved" && (
        <>
          <circle cx="12" cy="12" r="10.5" stroke="none" fill="currentColor" />
          <path
            d="m7.8 12 2.7 2.8L16.6 9"
            strokeWidth={2.5}
            stroke="var(--paper)"
          />
        </>
      )}
      {kind === "check" && <path d="m4 12 5 5L20 6" strokeWidth={2.5} />}
      {kind === "bad" && (
        <>
          <circle cx="12" cy="12" r="10.5" stroke="none" fill="currentColor" />
          <path d="M12 6.8v6m0 4v.1" strokeWidth={2.4} stroke="var(--paper)" />
        </>
      )}
      {kind === "retry" && (
        <path d="M3 4v6h6M3 10a9 9 0 1 1 1.7 8M12 7v5l3 2" />
      )}
      {kind === "more" && <path d="m9 5 7 7-7 7" />}
      {kind === "minus" && (
        <>
          <circle cx="12" cy="12" r="9" />
          <path d="M8 12h8" />
        </>
      )}
    </svg>
  );
}

interface BranchRowProps {
  branch: WriteBranch;
  panelId: string;
  isExpanded: boolean;
  canRetry: boolean;
  showInlineRetry: boolean;
  onToggle: () => void;
  onRetry: () => void;
}

function WriteBranchItem({
  branch,
  panelId,
  isExpanded,
  canRetry,
  showInlineRetry,
  onToggle,
  onRetry,
}: BranchRowProps) {
  const detailsRef = useRef<HTMLDivElement>(null);
  const state = branchVisualState(branch.status);
  const headIcon = branchHeadIcon(branch.status);
  const cleanPaths = useMemo(
    () =>
      branch.paths.map((item) => item.trim()).filter((item) => item.length > 0),
    [branch.paths],
  );
  const hasSteps = branch.steps.length > 0;
  const hasPaths = cleanPaths.length > 0;
  const hasDetails = hasSteps || hasPaths;
  const terminal = isTerminalBranchStatus(branch.status);
  const summaryText =
    branch.summary.trim() || defaultBranchSummary(branch.status);
  const showWaitingSkeleton = branch.status === "running" && !hasSteps;

  useEffect(() => {
    const node = detailsRef.current;
    if (!node) return;
    node.inert = !isExpanded;
  }, [isExpanded]);

  return (
    <div className="fw-tree" data-state={state} data-status={branch.status}>
      <button
        type="button"
        className="fw-title"
        disabled={!hasDetails}
        aria-expanded={hasDetails ? isExpanded : undefined}
        aria-controls={hasDetails ? panelId : undefined}
        onClick={onToggle}
      >
        <span className="fw-mark">
          <Glyph kind={headIcon} />
        </span>
        <span className="fw-headline fw-in">{branch.title}</span>
        <span className="fw-clock">{formatElapsedMs(branch.elapsedMs)}</span>
        <span className="fw-chev" aria-hidden="true">
          <Glyph kind="more" size={12} />
        </span>
      </button>

      {hasDetails && (
        <div
          id={panelId}
          ref={detailsRef}
          className={classNames("fw-reveal", isExpanded && "on")}
          aria-hidden={!isExpanded}
          data-expanded={isExpanded ? "true" : "false"}
        >
          <div>
            <div className="fw-sheet">
              {branch.steps.map((step, index) => {
                const showPathsRow = hasPaths && isExpanded;
                const isLastChild =
                  !showPathsRow && index === branch.steps.length - 1;
                const isCurrent = step.status === "active";
                const isError = step.status === "error";
                const isPending = step.status === "pending";
                return (
                  <div
                    key={`${index}:${step.label}`}
                    className={classNames(
                      "fw-row fw-step",
                      isLastChild && "fw-last",
                    )}
                    data-current={isCurrent ? "true" : "false"}
                    data-error={isError ? "true" : "false"}
                    data-pending={isPending ? "true" : "false"}
                  >
                    <span className="fw-mark">
                      <Glyph kind={stepIcon(step)} />
                    </span>
                    <div className="fw-row-body">
                      <span className="fw-in fw-verb">{step.label}</span>
                    </div>
                  </div>
                );
              })}

              {hasPaths && (
                <div
                  className="fw-row fw-step fw-paths-row fw-last"
                  hidden={!isExpanded}
                >
                  <span className="fw-mark">
                    <Glyph kind="paper" />
                  </span>
                  <div className="fw-row-body">
                    <span className="fw-paths-label">涉及文件</span>
                    <ul className="fw-paths-list">
                      {cleanPaths.map((filePath) => (
                        <li key={filePath} className="fw-file">
                          {filePath}
                        </li>
                      ))}
                    </ul>
                  </div>
                </div>
              )}
            </div>
          </div>
        </div>
      )}

      {showWaitingSkeleton && (
        <div className="fw-row fw-wait" aria-hidden="true">
          <span className="fw-mark">
            <Glyph kind="spin" />
          </span>
          <div className="fw-skeleton" />
        </div>
      )}

      {terminal && (
        <div className="fw-row fw-result" data-tone={state}>
          <span className="fw-mark">
            <Glyph kind={branchResultIcon(branch.status)} />
          </span>
          <div className="fw-result-main">
            <span className="fw-in fw-result-text">{summaryText}</span>
            {showInlineRetry && (
              <button
                type="button"
                className="fw-inline-retry"
                disabled={!canRetry}
                onClick={onRetry}
              >
                重新预览
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

export function PersonaWriteTree({
  branches,
  intent,
  phase,
  totalElapsedMs,
  replayFrames,
  onStop,
  onRetry,
}: WriteTreeProps) {
  const baseId = useId();
  const reducedMotion = useReducedMotion();
  const sourceKey = useMemo(
    () => buildSourceKey(branches, intent),
    [branches, intent],
  );

  const [manualExpanded, setManualExpanded] = useState<
    Readonly<Record<string, boolean>>
  >({});
  const [autoCollapsedIds, setAutoCollapsedIds] = useState<
    Readonly<Record<string, true>>
  >(() => {
    if (phase !== "finished") return {};
    const initial: Record<string, true> = {};
    for (const branch of branches) {
      if (branch.status === "verified") {
        initial[branch.id] = true;
      }
    }
    return initial;
  });

  const [replaySession, setReplaySession] = useState<ReplaySession | null>(
    null,
  );
  const [replayManualExpanded, setReplayManualExpanded] = useState<
    Readonly<Record<string, boolean>>
  >({});
  const [replayAutoCollapsed, setReplayAutoCollapsed] = useState<
    Readonly<Record<string, true>>
  >({});

  const collapseTimersRef = useRef<Map<string, number>>(new Map());

  const isReplaying =
    phase === "finished" &&
    replaySession !== null &&
    replaySession.sourceKey === sourceKey;
  const activeFrame =
    isReplaying && replaySession
      ? replaySession.frames[
          Math.min(replaySession.index, replaySession.frames.length - 1)
        ]
      : null;

  const displayPhase = activeFrame ? activeFrame.phase : phase;
  const displayBranches = activeFrame ? activeFrame.branches : branches;
  const displayTotalElapsedMs = activeFrame
    ? activeFrame.totalElapsedMs
    : (totalElapsedMs ?? computeTotalElapsedMs(branches));
  const isReplayFinished =
    isReplaying &&
    replaySession !== null &&
    replaySession.index >= replaySession.frames.length - 1;

  const activeMode = isReplaying ? "replay" : "live";
  const activeManualExpanded = isReplaying
    ? replayManualExpanded
    : manualExpanded;
  const activeAutoCollapsed = isReplaying
    ? replayAutoCollapsed
    : autoCollapsedIds;

  // Clear stale live auto-collapse entries asynchronously if a branch leaves "verified"
  // (for example, rolled back to "restored" or restarted in a new batch).
  useEffect(() => {
    const staleIds = Object.keys(autoCollapsedIds).filter((id) => {
      const match = branches.find((branch) => branch.id === id);
      return !match || match.status !== "verified";
    });
    if (staleIds.length === 0) return;
    const timerId = window.setTimeout(() => {
      setAutoCollapsedIds((prev) => {
        let changed = false;
        const next: Record<string, true> = { ...prev };
        for (const id of staleIds) {
          if (next[id]) {
            delete next[id];
            changed = true;
          }
        }
        return changed ? next : prev;
      });
    }, 0);
    return () => window.clearTimeout(timerId);
  }, [branches, autoCollapsedIds]);

  // Schedule independent 680ms auto-collapse timers per verified branch.
  useEffect(() => {
    const timers = collapseTimersRef.current;
    const neededKeys = new Set<string>();

    if (!reducedMotion) {
      for (const branch of displayBranches) {
        const key = `${activeMode}:${branch.id}`;
        if (
          branch.status === "verified" &&
          !activeAutoCollapsed[branch.id] &&
          activeManualExpanded[branch.id] === undefined
        ) {
          neededKeys.add(key);
          if (!timers.has(key)) {
            const branchId = branch.id;
            const modeSnapshot = activeMode;
            const timerId = window.setTimeout(() => {
              timers.delete(key);
              if (modeSnapshot === "replay") {
                setReplayAutoCollapsed((prev) =>
                  prev[branchId] ? prev : { ...prev, [branchId]: true },
                );
              } else {
                setAutoCollapsedIds((prev) =>
                  prev[branchId] ? prev : { ...prev, [branchId]: true },
                );
              }
            }, AUTO_COLLAPSE_MS);
            timers.set(key, timerId);
          }
        }
      }
    }

    for (const [key, timerId] of timers.entries()) {
      if (!neededKeys.has(key)) {
        window.clearTimeout(timerId);
        timers.delete(key);
      }
    }
  }, [
    displayBranches,
    activeAutoCollapsed,
    activeManualExpanded,
    activeMode,
    reducedMotion,
  ]);

  // Clear all pending collapse timers on unmount.
  useEffect(() => {
    const timers = collapseTimersRef.current;
    return () => {
      for (const timerId of timers.values()) {
        window.clearTimeout(timerId);
      }
      timers.clear();
    };
  }, []);

  // Advance read-only replay frames without sending any write requests.
  const replaySourceKey = replaySession?.sourceKey ?? null;
  const replayFrameCount = replaySession?.frames.length ?? 0;
  const replayAtEnd =
    replaySession !== null &&
    replaySession.index >= replaySession.frames.length - 1;

  useEffect(() => {
    if (!isReplaying || replaySourceKey === null || replayAtEnd) return;
    const cadenceMs = replayStepCadenceMs(replayFrameCount, reducedMotion);
    const timerId = window.setInterval(() => {
      setReplaySession((current) => {
        if (!current || current.sourceKey !== replaySourceKey) return current;
        if (current.index + 1 >= current.frames.length) return current;
        return { ...current, index: current.index + 1 };
      });
    }, cadenceMs);
    return () => window.clearInterval(timerId);
  }, [
    isReplaying,
    replaySourceKey,
    replayFrameCount,
    replayAtEnd,
    reducedMotion,
  ]);

  const uniquePaths = useMemo(
    () => uniquePathsOf(displayBranches),
    [displayBranches],
  );
  const verifiedBranchCount = useMemo(
    () =>
      displayBranches.filter((branch) => branch.status === "verified").length,
    [displayBranches],
  );
  const verifiedPathCount = useMemo(
    () => countVerifiedPaths(displayBranches),
    [displayBranches],
  );

  const presentation = useMemo(
    () =>
      deriveBatchPresentation(
        displayPhase,
        displayBranches,
        uniquePaths.length,
        isReplayFinished,
      ),
    [displayPhase, displayBranches, uniquePaths.length, isReplayFinished],
  );

  const canReplay = phase === "finished" && canReplayBranches(branches);
  const canInvokeRetry = phase === "finished" && !isReplaying;
  const intentText = intent.trim() || "写入所选配置";
  const subtitleText = isReplaying
    ? "过程回放 · 仅重播本次记录"
    : displayBranches.length > 0
      ? uniquePaths.length > 0
        ? `共 ${displayBranches.length} 项 · ${uniquePaths.length} 个文件`
        : `共 ${displayBranches.length} 项`
      : "逐项写入进度";

  function resolveBranchExpanded(branch: WriteBranch): boolean {
    const manual = activeManualExpanded[branch.id];
    if (manual !== undefined) return manual;
    switch (branch.status) {
      case "running":
      case "failed":
      case "uncertain":
        return true;
      case "verified":
        return !reducedMotion && !activeAutoCollapsed[branch.id];
      case "waiting":
      case "stopped":
      case "restored":
        return false;
    }
  }

  function handleToggleBranch(branch: WriteBranch): void {
    const nextExpanded = !resolveBranchExpanded(branch);
    if (isReplaying) {
      setReplayManualExpanded((prev) => ({
        ...prev,
        [branch.id]: nextExpanded,
      }));
    } else {
      setManualExpanded((prev) => ({
        ...prev,
        [branch.id]: nextExpanded,
      }));
    }
  }

  function handleStartReplay(): void {
    if (!canReplay) return;
    const frames = replayFrames?.() ?? buildReplayFrames(branches);
    setReplayManualExpanded({});
    setReplayAutoCollapsed({});
    setReplaySession({
      sourceKey,
      frames,
      index: 0,
    });
  }

  function handleStopReplay(): void {
    setReplaySession(null);
    setReplayManualExpanded({});
    setReplayAutoCollapsed({});
  }

  function handleRetry(): void {
    if (!canInvokeRetry) return;
    setManualExpanded({});
    setAutoCollapsedIds({});
    onRetry();
  }

  function handleStop(): void {
    if (phase !== "running" || isReplaying) return;
    onStop();
  }

  const planRowContent = (() => {
    if (displayBranches.length === 0) {
      if (displayPhase === "stopping") {
        return {
          icon: "spin" as GlyphKind,
          text: "正在取消本次写入",
          shine: true,
        };
      }
      if (displayPhase === "finished") {
        return {
          icon: "minus" as GlyphKind,
          text: "本次没有需要写入的条目",
          shine: false,
        };
      }
      return {
        icon: "spin" as GlyphKind,
        text: "正在核对原有内容",
        shine: true,
      };
    }

    return {
      icon: "split" as GlyphKind,
      text:
        uniquePaths.length > 0
          ? `${displayBranches.length} 项内容，涉及 ${uniquePaths.length} 个文件`
          : `共 ${displayBranches.length} 项内容`,
      shine: false,
    };
  })();

  const checkedStatText = presentation.hideCountsForUncertainty
    ? "—"
    : `${verifiedBranchCount}/${displayBranches.length}`;
  const filesStatText = presentation.hideCountsForUncertainty
    ? "—"
    : `${verifiedPathCount}/${uniquePaths.length}`;

  return (
    <section
      className="fyw"
      lang="zh-CN"
      aria-label="写入进度"
      data-mode={activeMode}
      data-phase={displayPhase}
    >
      <header className="fw-top">
        <div className="fw-glyph" aria-hidden="true">
          <Glyph kind="pencil" size={21} />
        </div>
        <div className="fw-name">
          <strong>写入配置</strong>
          <div>{subtitleText}</div>
        </div>
        <div
          className="fw-badge"
          role="status"
          aria-live="polite"
          data-tone={presentation.badgeTone}
        >
          <Glyph kind={presentation.badgeIcon} size={13} />
          <span className="fw-in">{presentation.badgeLabel}</span>
        </div>
      </header>

      <div className="fw-paper">
        <div className="fw-root">
          <div className="fw-row fw-aim">
            <span className="fw-mark">
              <Glyph kind="dot" />
            </span>
            <div className="fw-row-body">{intentText}</div>
          </div>

          <div className="fw-row fw-plan">
            <span className="fw-mark">
              <Glyph kind={planRowContent.icon} />
            </span>
            <div className="fw-row-body">
              <span
                className={classNames(
                  "fw-in",
                  planRowContent.shine && "fw-shine",
                )}
              >
                {planRowContent.text}
              </span>
            </div>
          </div>

          {displayBranches.map((branch, index) => {
            const isExpanded = resolveBranchExpanded(branch);
            const showInlineRetry =
              !isReplaying &&
              (branch.status === "failed" || branch.status === "uncertain");
            return (
              <WriteBranchItem
                key={branch.id}
                branch={branch}
                panelId={`${baseId}-branch-${index}`}
                isExpanded={isExpanded}
                canRetry={canInvokeRetry}
                showInlineRetry={showInlineRetry}
                onToggle={() => handleToggleBranch(branch)}
                onRetry={handleRetry}
              />
            );
          })}

          {presentation.showAnswer && (
            <div className="fw-answer" data-tone={presentation.answerTone}>
              <div className="fw-row fw-answer-name">
                <span className="fw-mark">
                  <Glyph kind={presentation.answerIcon} />
                </span>
                <div className="fw-row-body">
                  <span
                    className={classNames(
                      "fw-in",
                      presentation.answerIcon === "spin" && "fw-shine",
                    )}
                  >
                    {presentation.answerTitle}
                  </span>
                </div>
              </div>
              {presentation.answerPoints.length > 0 && (
                <div className="fw-answer-text">
                  {presentation.answerPoints.map((pointText, index) => (
                    <div key={pointText} className="fw-point">
                      <span className="fw-num">{index + 1}</span>
                      <span className="fw-in">{pointText}</span>
                    </div>
                  ))}
                </div>
              )}
            </div>
          )}
        </div>
      </div>

      <footer className="fw-foot">
        <div className="fw-stat">
          <span>耗时</span>
          <b>{formatElapsedMs(displayTotalElapsedMs)}</b>
        </div>
        <div className="fw-stat">
          <span>已核对</span>
          <b>{checkedStatText}</b>
        </div>
        <div className="fw-stat">
          <span>文件</span>
          <b>{filesStatText}</b>
        </div>

        <div className="fw-actions">
          {isReplaying ? (
            <button
              type="button"
              className="fw-action"
              onClick={handleStopReplay}
            >
              结束回放
            </button>
          ) : phase === "running" ? (
            <button type="button" className="fw-action" onClick={handleStop}>
              停止
            </button>
          ) : phase === "stopping" ? (
            <button type="button" className="fw-action" disabled>
              正在停止
            </button>
          ) : phase === "verifying" ? (
            <button type="button" className="fw-action" disabled>
              正在核对
            </button>
          ) : presentation.needsRetry ? (
            <>
              {canReplay && (
                <button
                  type="button"
                  className="fw-extra"
                  onClick={handleStartReplay}
                >
                  回看过程
                </button>
              )}
              <button type="button" className="fw-action" onClick={handleRetry}>
                重新预览
              </button>
            </>
          ) : canReplay ? (
            <button
              type="button"
              className="fw-action"
              onClick={handleStartReplay}
            >
              回看过程
            </button>
          ) : null}
        </div>
      </footer>
    </section>
  );
}
