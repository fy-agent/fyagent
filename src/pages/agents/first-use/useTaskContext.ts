import { useEffect, useState } from "react";
import type {
  ContextApproval,
  ContextPreview,
} from "../../../shared/features/workbench-context";
import { useFeatures } from "../../../shared/features/provider";
interface Subject {
  promptText: string;
  source: { revision: string };
}
interface Choice {
  subject: Subject;
  excludedIds: string[];
  preferProject: string[];
}
interface Checked {
  choice: Choice;
  scope: string;
  preview: ContextPreview | null;
}
export function useTaskContext(subject: Subject | null, scope: string | null) {
  const { ports } = useFeatures();
  const [edit, setEdit] = useState<Choice | null>(null);
  const [checked, setChecked] = useState<Checked | null>(null);
  // An approval belongs only to the exact confirmation on screen. Returning to
  // an earlier prompt never reuses a decision for a later confirmation.
  if (subject && edit?.subject !== subject)
    setEdit({ subject, excludedIds: [], preferProject: [] });
  if (!subject && edit) setEdit(null);
  if (!subject && checked) setChecked(null);
  useEffect(() => {
    if (!scope || !subject || !edit || edit.subject !== subject) return;
    let live = true;
    const { promptText, source } = subject;
    const { excludedIds, preferProject } = edit;
    void ports.workbenchContext
      .inspect(scope, {
        promptText,
        sourceRevision: source.revision,
        excludedIds,
        preferProject,
      })
      .then(
        (preview) => {
          if (live) setChecked({ choice: edit, scope, preview });
        },
        () => {
          if (live) setChecked({ choice: edit, scope, preview: null });
        },
      );
    return () => {
      live = false;
    };
  }, [scope, subject, edit, ports.workbenchContext]);
  if (!subject || !scope || !edit || edit.subject !== subject) return null;
  const preview =
    checked?.choice === edit && checked.scope === scope
      ? checked.preview
      : undefined;
  const approval: ContextApproval | null =
    preview && !preview.blocked
      ? {
          digest: preview.digest,
          excludedIds: edit.excludedIds,
          preferProject: edit.preferProject,
        }
      : null;
  return { preview, approval, edit, setEdit };
}
