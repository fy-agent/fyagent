/** Local workbench only. No window, focus or provider authority comes from JS. */
export interface SaveRequest {
  text: string;
  documentRevision: number;
  acknowledgePendingId?: string;
}

interface Range {
  documentRevision: number;
  start: number;
  end: number;
}

export interface SelectionRequest extends Range {
  text: string;
}

interface DraftVersion {
  draftId: string;
  draftVersion: number;
}

export type ConfirmRequest = Range & DraftVersion;
export interface ReplaceRequest extends ConfirmRequest {
  actionId: string;
}

export interface UndoRequest {
  documentRevision: number;
  actionId: string;
  replaceActionId: string;
}

export interface Review extends DraftVersion {
  documentRevision: number;
  original: string;
  model: string;
  billing: string;
}

export interface Snapshot {
  text: string;
  documentRevision: number;
  draft: (DraftVersion & { original: string; proposed: string }) | null;
  receipt: {
    kind: "replace" | "undo";
    actionId: string;
    confirmedVersion: number;
  } | null;
  pendingId: string | null;
}

export const REWRITE_ERRORS = [
  "unsafe_input",
  "not_focused",
  "invalid_selection",
  "too_long",
  "stale",
  "expired",
  "source_changed",
  "unavailable",
  "offline",
  "needs_auth",
  "failed",
  "pending_verification",
  "storage",
  "invalid_result",
] as const;
export type RewriteError = (typeof REWRITE_ERRORS)[number];

export interface SelectionRewritePort {
  read(): Promise<Snapshot>;
  save(request: SaveRequest): Promise<Snapshot>;
  prepare(request: SelectionRequest): Promise<Review>;
  generate(request: ConfirmRequest): Promise<Snapshot>;
  replace(request: ReplaceRequest): Promise<Snapshot>;
  undo(request: UndoRequest): Promise<Snapshot>;
  copy(text: string): Promise<void>;
}
