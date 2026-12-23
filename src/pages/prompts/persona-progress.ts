import { useEffect, useRef, useState } from "react";
import {
  PERSONA_APP_LABELS,
  PersonaPortError,
  type PersonaFileResult,
  type PersonaPort,
  type PersonaProgress,
  type PersonaReport,
} from "../../shared/features/persona";
import type { WriteBranch, WriteTreeProps } from "./PersonaWriteTree";

export interface WriteRun {
  preview: PersonaReport;
  events: PersonaProgress[];
  phase: WriteTreeProps["phase"];
  result?: PersonaReport;
  started: number;
  duration?: number;
}

const stepName: Record<PersonaProgress["stage"], string> = {
  reading: "读取原文",
  writing: "写入配置",
  checking: "重新读取并核对",
  verified: "核对完成",
  failed: "未能完成",
  restoring: "恢复本次修改",
  restored: "已恢复原状",
  finalizing: "核对本次结果",
};

const labelFor = (file: PersonaFileResult) =>
  file.targets.map((app) => PERSONA_APP_LABELS[app]).join("、");
type FileStep = {
  file: PersonaFileResult;
  events: PersonaProgress[];
};

function branch(
  id: string,
  title: string,
  files: FileStep[],
  phase: WriteRun["phase"],
  now: number,
  lost: boolean,
): WriteBranch {
  const done = phase === "finished";
  const any = (state: PersonaFileResult["status"]) =>
    files.some(({ file }) => file.status === state);
  const last = (row: FileStep) => row.events.at(-1)?.stage;
  const hasError =
    any("incomplete") ||
    any("conflict") ||
    any("failed") ||
    files.some((row) => last(row) === "failed");
  // Preview equality can go stale before confirmation. In live and replay
  // frames only this run's event counts. Its final report supersedes events.
  const isVerified = (row: FileStep) =>
    !lost &&
    (done
      ? row.file.status === "written" || row.file.status === "unchanged"
      : last(row) === "verified");
  const verified = files.every(isVerified);
  const status: WriteBranch["status"] =
    lost || any("unverified")
      ? "uncertain"
      : hasError
        ? "failed"
        : any("restored") || files.some((row) => last(row) === "restored")
          ? "restored"
          : any("stopped")
            ? "stopped"
            : verified
              ? "verified"
              : files.some((row) => row.events.length)
                ? "running"
                : "waiting";
  const steps: WriteBranch["steps"] = [];
  const spans: [number, number][] = [];
  for (const row of files) {
    const { file, events } = row;
    const prefix = labelFor(file) + " · ";
    const start = file.startedMs ?? events[0]?.atMs;
    if (start !== undefined) {
      const closed =
        done || ["verified", "failed", "restored"].includes(last(row) ?? "");
      spans.push([
        start,
        file.elapsedMs !== undefined
          ? start + file.elapsedMs
          : closed
            ? (events.at(-1)?.atMs ?? start)
            : now,
      ]);
    }
    const issue =
      file.status === "incomplete"
        ? "缺少运行环境"
        : file.status === "conflict"
          ? "原文有变化，请核对差异"
          : file.status === "failed"
            ? "无法完成写入"
            : file.status === "unverified"
              ? "结果待核对"
              : null;
    // A progress stream is advisory. Without it the native result is the
    // only defensible step, including on a very fast local write.
    for (const [i, event] of events.entries()) {
      if (event.stage === "failed" && issue) continue;
      const current = i === events.length - 1;
      const pending =
        current &&
        !done &&
        !["verified", "failed", "restored"].includes(event.stage);
      const interrupted =
        current && done && (lost || !!issue || file.status === "stopped");
      steps.push({
        label: prefix + stepName[event.stage],
        status:
          event.stage === "failed" || interrupted
            ? "error"
            : pending
              ? "active"
              : "done",
      });
    }
    if (issue) steps.push({ label: prefix + issue, status: "error" });
    else if (file.status === "stopped")
      steps.push({ label: prefix + "未写入", status: "pending" });
    else if (
      !events.length ||
      (done && last(row) !== "verified" && last(row) !== "restored")
    ) {
      const waiting = !done;
      const text = lost
        ? "结果待核对"
        : waiting
          ? "等待处理"
          : file.status === "unchanged"
            ? "与原文一致"
            : file.status === "written"
              ? "已写入并核对"
              : file.status === "restored"
                ? "已恢复原状"
                : "等待处理";
      steps.push({
        label: prefix + text,
        status: lost ? "error" : waiting ? "pending" : "done",
      });
    }
  }
  const elapsedMs = spans.length
    ? Math.max(
        0,
        Math.round(
          Math.max(...spans.map((s) => s[1])) -
            Math.min(...spans.map((s) => s[0])),
        ),
      )
    : 0;
  const targets = [
    ...new Set(
      files.flatMap(({ file }) =>
        file.targets.map((t) => PERSONA_APP_LABELS[t]),
      ),
    ),
  ].join("、");
  const summary: Record<WriteBranch["status"], string> = {
    waiting: "等待写入",
    running: phase === "stopping" ? "正在停止并恢复" : "正在处理",
    verified: files.every(({ file }) => file.status === "unchanged")
      ? "文件内容一致"
      : targets + " 已核对",
    failed: any("conflict")
      ? "文件有变化，保留了外部修改"
      : any("incomplete")
        ? "缺少运行环境，请安装后重新预览"
        : "部分内容未完成，请检查后重新预览",
    uncertain: "结果待核对，请先检查文件",
    stopped: "已停止，未继续写入",
    restored: "已停止，本次修改已恢复",
  };
  return {
    id,
    title,
    status,
    elapsedMs,
    steps,
    summary: summary[status],
    paths: files.map((row) => row.file.path).filter(Boolean),
    verifiedPaths: files
      .filter(isVerified)
      .map((row) => row.file.path)
      .filter(Boolean),
  };
}

export function writeBranches(
  run: WriteRun,
  titles: ReadonlyMap<string, string>,
  now: number,
): WriteBranch[] {
  const groups = new Map<string, FileStep[]>();
  const files = run.result?.files ?? run.preview.files;
  for (const [index, file] of files.entries()) {
    const events = run.events.filter(
      (event) => event.fileIndex === index && event.stage !== "finalizing",
    );
    const ids = file.documentIds.length
      ? file.documentIds
      : [`withdraw-${index}`];
    for (const id of ids) {
      const rows = groups.get(id) ?? [];
      rows.push({ file, events });
      groups.set(id, rows);
    }
  }
  return Array.from(groups, ([id, rows]) =>
    branch(
      id,
      titles.get(id) ?? `${labelFor(rows[0].file)} · 更新配置`,
      rows,
      run.phase,
      now,
      run.phase === "finished" && !run.result,
    ),
  );
}

// Rebuild from the original channel order, including shared files, without a
// second IPC request. No synthetic steps or time-based success transitions.
export function recordedFrames(
  run: WriteRun,
  titles: ReadonlyMap<string, string>,
) {
  const frames = run.events.map((event, index) => {
    const events = run.events.slice(0, index + 1);
    const phase: WriteRun["phase"] = events.some((e) => e.stage === "restoring")
      ? "stopping"
      : events.some((e) => e.stage === "finalizing")
        ? "verifying"
        : "running";
    return {
      phase: phase as WriteRun["phase"],
      totalElapsedMs: event.atMs,
      branches: writeBranches(
        { ...run, events, phase, result: undefined },
        titles,
        event.atMs,
      ),
    };
  });
  const totalElapsedMs = run.duration ?? run.events.at(-1)?.atMs ?? 0;
  frames.push({
    phase: "finished",
    totalElapsedMs,
    branches: writeBranches(run, titles, totalElapsedMs),
  });
  return frames;
}

function matchesPreview(preview: PersonaReport, result: PersonaReport) {
  return (
    result.scope === preview.scope &&
    result.revision === preview.revision &&
    result.files.length === preview.files.length &&
    result.files.every((file, index) => {
      const before = preview.files[index];
      if (file.targets.join() !== before.targets.join()) return false;
      if (file.status !== "written" && file.status !== "restored") return true;
      return (
        before.status === "ready" &&
        file.path === before.path &&
        file.instance === before.instance &&
        file.after === before.after &&
        file.documentIds.join() === before.documentIds.join()
      );
    })
  );
}

export function usePersonaWrite(port: PersonaPort) {
  const [run, setRun] = useState<WriteRun | null>(null);
  const [time, setTime] = useState(0);
  const [stopError, setStopError] = useState(false);
  const active = useRef<string | null>(null);
  const started = run?.started;
  const finished = run?.phase === "finished";
  useEffect(() => {
    if (started === undefined || finished) return;
    const timer = window.setInterval(
      () => setTime(performance.now() - started),
      80,
    );
    return () => window.clearInterval(timer);
  }, [started, finished]);
  const apply = async (preview: PersonaReport) => {
    const token = preview.token;
    if (!token || active.current) throw new PersonaPortError("stale");
    active.current = token;
    setStopError(false);
    setTime(0);
    const begin = performance.now();
    setRun({
      preview,
      events: [],
      phase: "running",
      started: begin,
    });
    try {
      const result = await port.apply({ token }, (event) => {
        if (active.current !== token || !preview.files[event.fileIndex]) return;
        setRun((current) =>
          current?.preview.token !== token || current.phase === "finished"
            ? current
            : {
                ...current,
                events: [...current.events, event],
                phase:
                  event.stage === "finalizing"
                    ? "verifying"
                    : event.stage === "restoring"
                      ? "stopping"
                      : current.phase,
              },
        );
      });
      if (!matchesPreview(preview, result))
        throw new PersonaPortError("pending_verification");
      const duration = performance.now() - begin;
      setRun(
        (current) =>
          current && { ...current, result, duration, phase: "finished" },
      );
      return result;
    } catch (error) {
      const duration = performance.now() - begin;
      setRun(
        (current) => current && { ...current, duration, phase: "finished" },
      );
      throw error;
    } finally {
      active.current = null;
    }
  };
  const stop = async () => {
    const token = active.current;
    if (!token || run?.phase !== "running") return;
    setStopError(false);
    setRun((current) =>
      current && current.phase === "running"
        ? { ...current, phase: "stopping" }
        : current,
    );
    try {
      const accepted = await port.cancel({ token });
      if (!accepted && active.current === token)
        setRun((current) =>
          current?.phase === "stopping"
            ? { ...current, phase: "verifying" }
            : current,
        );
    } catch {
      if (active.current === token) {
        setStopError(true);
        setRun((current) =>
          current?.phase === "stopping"
            ? { ...current, phase: "running" }
            : current,
        );
      }
    }
  };
  return {
    run,
    time,
    apply,
    stop,
    stopError,
    clear: () => {
      if (!active.current) setRun(null);
    },
  };
}
