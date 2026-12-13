/* eslint-disable react-refresh/only-export-components */
import { CheckCircleIcon } from "@phosphor-icons/react/dist/csr/CheckCircle";
import { WarningCircleIcon } from "@phosphor-icons/react/dist/csr/WarningCircle";
import { useCallback, useRef, useState, type ReactNode } from "react";

import type { ChangeJobSnapshot } from "../../shared/features/change-plans";
import { classNames } from "../../shared/design-system/classNames";
import { InlineNotice } from "../../shared/ui/primitives";

export type Notice = {
  tone: "info" | "warning" | "error";
  title: string;
  description?: string;
};

export type FieldNotices<K extends string> = Partial<Record<K, Notice>>;

export function useFieldNotices<K extends string>() {
  const [notices, setNotices] = useState<FieldNotices<K>>({});

  const show = (field: K, notice: Notice) => {
    setNotices({ [field]: notice } as FieldNotices<K>);
  };

  const patch = (field: K, notice: Notice) => {
    setNotices((current) => ({ ...current, [field]: notice }));
  };

  const clear = () => setNotices({});

  const dismiss = (field: K) => {
    setNotices((current) => {
      if (current[field] === undefined) return current;
      const next = { ...current };
      delete next[field];
      return next;
    });
  };

  return { notices, setNotices, show, patch, clear, dismiss };
}

/** The save button is disabled after submission. Keep the live notice separate from focus. */
export function useSaveReceiptFocus() {
  const receiptButtonRef = useRef<HTMLButtonElement>(null);
  const pending = useRef<{ planId: string; button: HTMLButtonElement } | null>(
    null,
  );
  const rememberSave = useCallback((planId?: string) => {
    const button = receiptButtonRef.current;
    pending.current = planId && button ? { planId, button } : null;
  }, []);
  const focusSavedReceipt = useCallback((job: ChangeJobSnapshot) => {
    const submitted = pending.current;
    if (
      !submitted ||
      submitted.planId !== job.planId ||
      job.status !== "succeeded"
    )
      return;
    requestAnimationFrame(() => {
      if (submitted !== pending.current) return;
      pending.current = null;
      const button = submitted.button;
      if (
        button !== receiptButtonRef.current ||
        !button.isConnected ||
        document.activeElement !== document.body ||
        button.disabled ||
        button.closest("[inert], [hidden]")
      )
        return;
      button.focus({ preventScroll: true });
      // The undo notice leaves the bottom of this pane clear, even when zoomed.
      button.scrollIntoView?.({ block: "end", inline: "nearest" });
    });
  }, []);
  return { receiptButtonRef, rememberSave, focusSavedReceipt };
}

export function focusControl(node: HTMLElement | null) {
  node?.focus();
  node?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
}

export function isErrorNotice(notice: Notice | undefined): boolean {
  return notice?.tone === "error";
}

export function FieldFeedback({
  id,
  notice,
}: {
  id?: string;
  notice: Notice | null | undefined;
}) {
  if (!notice) return null;
  const Icon = notice.tone === "info" ? CheckCircleIcon : WarningCircleIcon;
  return (
    <div className={`fy-models-feedback fy-models-feedback-${notice.tone}`}>
      <InlineNotice tone={notice.tone}>
        <span className="fy-models-feedback-icon" aria-hidden>
          <Icon size={16} weight="fill" />
        </span>
        <div className="fy-models-feedback-copy" id={id}>
          <strong>{notice.title}</strong>
          {notice.description ? <p>{notice.description}</p> : null}
        </div>
      </InlineNotice>
    </div>
  );
}

export function ModelsSection({
  title,
  titleId,
  invalid = false,
  children,
  className,
  testId,
  ariaLabel,
}: {
  title?: string;
  titleId?: string;
  invalid?: boolean;
  children: ReactNode;
  className?: string;
  testId?: string;
  ariaLabel?: string;
}) {
  return (
    <section
      className={classNames("fy-models-section", className)}
      data-invalid={invalid || undefined}
      data-testid={testId}
      aria-label={ariaLabel}
      aria-labelledby={titleId}
    >
      {title ? (
        <h3 id={titleId} className="fy-models-section-title">
          {title}
        </h3>
      ) : null}
      {children}
    </section>
  );
}
