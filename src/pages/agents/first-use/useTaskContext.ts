import { useEffect, useState } from "react";
import type {
  ContextApproval,
  ContextPreview,
  ContextRequest,
  WorkbenchContextPort,
} from "../../../shared/features/workbench-context";
import { useFeatures } from "../../../shared/features/provider";
import {
  isToolExpired,
  isValidToolExpiry,
  useToolExpiry,
} from "./useToolExpiry";

const MAX_TOOL_IDS = 32;

interface Subject {
  promptText: string;
  source: { revision: string };
}
interface Choice {
  subject: Subject;
  scope: string;
  excludedIds: string[];
  preferProject: string[];
  toolIds: string[];
}
interface Checked {
  choice: Choice;
  scope: string;
  port: WorkbenchContextPort;
  preview: ContextPreview | null;
  checkedAt: number;
}

function normalizeToolIds(ids: readonly string[]): string[] {
  return [...new Set(ids)];
}

function toolSelectionMatches(
  preview: ContextPreview,
  requestedIds: readonly string[],
): boolean {
  if (requestedIds.length > MAX_TOOL_IDS) return false;
  const tools = preview.availableTools;
  if (!tools) return requestedIds.length === 0;
  const seenIds = new Set<string>();
  const seenNames = new Set<string>();
  const selectedIds = new Set<string>();
  let selectedTokens = 0;
  for (const tool of tools) {
    if (
      !Number.isSafeInteger(tool.estimatedTokens) ||
      tool.estimatedTokens <= 0 ||
      !isValidToolExpiry(tool.expiresAt)
    ) {
      return false;
    }
    const nameKey = `${tool.serverId}\0${tool.toolName}`;
    if (seenIds.has(tool.id) || seenNames.has(nameKey)) return false;
    seenIds.add(tool.id);
    seenNames.add(nameKey);
    if (tool.selected) {
      if (tool.schema === null || tool.schema.length === 0) return false;
      selectedIds.add(tool.id);
      selectedTokens += tool.estimatedTokens;
    } else if (tool.schema !== null) {
      return false;
    }
  }
  if (
    selectedIds.size !== requestedIds.length ||
    preview.toolTokens !== selectedTokens
  ) {
    return false;
  }
  return requestedIds.every((id) => selectedIds.has(id));
}

export function useTaskContext(subject: Subject | null, scope: string | null) {
  const { ports } = useFeatures();
  const [edit, setEdit] = useState<Choice | null>(null);
  const [checked, setChecked] = useState<Checked | null>(null);
  const active = subject !== null && scope !== null;
  // An approval belongs only to the exact confirmation and project on screen.
  // Switching project/task or returning to an earlier prompt never reuses a
  // prior decision or tool selection.
  if (active && (edit?.subject !== subject || edit.scope !== scope)) {
    setEdit({
      subject,
      scope,
      excludedIds: [],
      preferProject: [],
      toolIds: [],
    });
    if (checked) setChecked(null);
  }
  if (!active && edit) setEdit(null);
  if (!active && checked) setChecked(null);
  useEffect(() => {
    if (
      !scope ||
      !subject ||
      !edit ||
      edit.subject !== subject ||
      edit.scope !== scope
    )
      return;
    let live = true;
    const { promptText, source } = subject;
    const { excludedIds, preferProject } = edit;
    const toolIds = normalizeToolIds(edit.toolIds);
    const request: ContextRequest = {
      promptText,
      sourceRevision: source.revision,
      excludedIds,
      preferProject,
      ...(toolIds.length > 0 ? { toolIds } : {}),
    };
    void ports.workbenchContext.inspect(scope, request).then(
      (preview) => {
        if (live)
          setChecked({
            choice: edit,
            scope,
            port: ports.workbenchContext,
            preview: toolSelectionMatches(preview, toolIds) ? preview : null,
            checkedAt: Date.now(),
          });
      },
      () => {
        if (live)
          setChecked({
            choice: edit,
            scope,
            port: ports.workbenchContext,
            preview: null,
            checkedAt: Date.now(),
          });
      },
    );
    return () => {
      live = false;
    };
  }, [scope, subject, edit, ports.workbenchContext]);
  const matchedCheck =
    subject !== null &&
    scope !== null &&
    edit !== null &&
    edit.subject === subject &&
    edit.scope === scope &&
    checked?.choice === edit &&
    checked.scope === scope &&
    checked.port === ports.workbenchContext
      ? checked
      : null;
  const preview = matchedCheck ? matchedCheck.preview : undefined;
  const selectedTools = preview?.availableTools?.filter(
    (tool) => tool.selected,
  );
  const [now] = useToolExpiry(selectedTools, matchedCheck?.checkedAt);
  if (
    !subject ||
    !scope ||
    !edit ||
    edit.subject !== subject ||
    edit.scope !== scope
  )
    return null;
  const toolIds = normalizeToolIds(edit.toolIds);
  const hasExpiredSelectedTool =
    selectedTools?.some((tool) => isToolExpired(tool.expiresAt, now)) ?? false;
  const approval: ContextApproval | null =
    preview &&
    !preview.blocked &&
    !hasExpiredSelectedTool &&
    toolSelectionMatches(preview, toolIds)
      ? {
          digest: preview.digest,
          excludedIds: edit.excludedIds,
          preferProject: edit.preferProject,
          ...(toolIds.length > 0 ? { toolIds } : {}),
        }
      : null;
  return { preview, approval, edit, setEdit };
}
