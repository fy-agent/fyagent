import { isChangeSnapshotId } from "../change-snapshots";

export const DEFAULT_UNDO_TOAST_DURATION_MS = 10_000;
const MAX_VISIBLE_UNDO_TOASTS = 3;

export type UndoToastStatus =
  | "ready"
  | "undoing"
  | "undone"
  | "already_undone"
  | "error";

export interface UndoToastInput {
  snapshotId: string;
  summary: string;
  apps?: readonly string[];
  durationMs?: number;
}

export interface UndoToastItem {
  readonly id: string;
  readonly snapshotId: string;
  readonly summary: string;
  readonly apps: readonly string[];
  readonly createdAt: number;
  readonly durationMs: number;
  readonly status: UndoToastStatus;
  readonly statusMessage?: string;
}

type Listener = () => void;
type HistoryOpenListener = (origin: HTMLElement | null) => void;

let toasts: readonly UndoToastItem[] = [];
let sequence = 0;
let activeConflictModalCount = 0;
const listeners = new Set<Listener>();
const pauseListeners = new Set<Listener>();
const historyListeners = new Set<HistoryOpenListener>();

function emitToasts(): void {
  for (const listener of listeners) {
    listener();
  }
}

function emitPause(): void {
  for (const listener of pauseListeners) {
    listener();
  }
}

export function getUndoToastsSnapshot(): readonly UndoToastItem[] {
  return toasts;
}

export function subscribeUndoToasts(listener: Listener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function getConflictModalPauseSnapshot(): boolean {
  return activeConflictModalCount > 0;
}

export function subscribeConflictModalPause(listener: Listener): () => void {
  pauseListeners.add(listener);
  return () => {
    pauseListeners.delete(listener);
  };
}

export function enterConflictModalPause(): () => void {
  activeConflictModalCount += 1;
  if (activeConflictModalCount === 1) emitPause();
  let released = false;
  return () => {
    if (released) return;
    released = true;
    activeConflictModalCount = Math.max(0, activeConflictModalCount - 1);
    if (activeConflictModalCount === 0) emitPause();
  };
}

export function subscribeChangeHistoryRequest(
  listener: HistoryOpenListener,
): () => void {
  historyListeners.add(listener);
  return () => {
    historyListeners.delete(listener);
  };
}

export function notifyUndoableChange(input: UndoToastInput): string | null {
  if (!isChangeSnapshotId(input.snapshotId)) return null;
  const summary = input.summary.trim();
  const apps = [...new Set((input.apps ?? []).filter(Boolean))];
  const durationMs =
    typeof input.durationMs === "number" &&
    Number.isFinite(input.durationMs) &&
    input.durationMs > 0
      ? input.durationMs
      : DEFAULT_UNDO_TOAST_DURATION_MS;

  const existing = toasts.find((item) => item.snapshotId === input.snapshotId);
  const id = existing?.id ?? `undo-toast-${++sequence}`;
  const nextItem: UndoToastItem = {
    id,
    snapshotId: input.snapshotId,
    summary: summary || "配置已更新",
    apps,
    createdAt: Date.now(),
    durationMs,
    status: "ready",
  };

  const withoutDuplicate = toasts.filter(
    (item) => item.snapshotId !== input.snapshotId,
  );
  toasts = [...withoutDuplicate, nextItem].slice(-MAX_VISIBLE_UNDO_TOASTS);
  emitToasts();
  return id;
}

export function updateUndoToast(
  id: string,
  patch: Partial<Pick<UndoToastItem, "status" | "statusMessage" | "summary">>,
): void {
  let changed = false;
  toasts = toasts.map((item) => {
    if (item.id !== id) return item;
    changed = true;
    return { ...item, ...patch };
  });
  if (changed) emitToasts();
}

export function markSnapshotUndoneInToasts(
  snapshotId: string,
  status: "undone" | "already_undone" = "undone",
): void {
  let changed = false;
  const statusMessage =
    status === "already_undone" ? "该变更已撤销" : "已撤销并恢复原配置";
  toasts = toasts.map((item) => {
    if (item.snapshotId !== snapshotId) return item;
    changed = true;
    return { ...item, status, statusMessage };
  });
  if (changed) emitToasts();
}

export function dismissUndoToast(id: string): void {
  const next = toasts.filter((item) => item.id !== id);
  if (next.length === toasts.length) return;
  toasts = next;
  emitToasts();
}

export function openChangeHistory(origin?: HTMLElement | null): void {
  const resolvedOrigin = origin ?? null;
  for (const listener of historyListeners) {
    listener(resolvedOrigin);
  }
}

export function resetUndoToastStore(): void {
  toasts = [];
  sequence = 0;
  const wasPaused = activeConflictModalCount > 0;
  activeConflictModalCount = 0;
  emitToasts();
  if (wasPaused) emitPause();
}
