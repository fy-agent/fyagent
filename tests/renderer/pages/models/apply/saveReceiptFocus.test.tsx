import { render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useSaveReceiptFocus } from "@/pages/models/feedback";
import type { ChangeJobSnapshot } from "@/shared/features/change-plans";
import { changeJobWire } from "../../../fixtures/changePlans";

const done: ChangeJobSnapshot = {
  ...changeJobWire,
  status: "succeeded",
  resultCode: "applied",
};

function harness() {
  let focus!: ReturnType<typeof useSaveReceiptFocus>;
  function Panel({ target }: { target: string }) {
    focus = useSaveReceiptFocus();
    return (
      <>
        <button key={target} ref={focus.receiptButtonRef}>
          {target}
        </button>
        <input aria-label="其他操作" />
      </>
    );
  }
  const view = render(<Panel target="当前应用" />);
  focus.rememberSave(done.planId);
  return {
    focus,
    switchTarget: () => view.rerender(<Panel target="其他应用" />),
  };
}

describe("confirmed receipt focus", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("ignores mismatched and unsuccessful receipts and focuses the same submission once", () => {
    const { focus } = harness();
    const entry = screen.getByRole("button");
    focus.focusSavedReceipt({ ...done, planId: "other-plan" });
    focus.focusSavedReceipt({ ...done, status: "failed" });
    focus.focusSavedReceipt({ ...done, status: "warning" });
    vi.advanceTimersByTime(40);
    expect(entry).not.toHaveFocus();
    focus.focusSavedReceipt(done);
    vi.advanceTimersByTime(40);
    expect(entry).toHaveFocus();
    entry.blur();
    focus.focusSavedReceipt(done);
    vi.advanceTimersByTime(40);
    expect(entry).not.toHaveFocus();
  });

  it("keeps the saved record control clear of the undo notice", () => {
    const { focus } = harness();
    const entry = screen.getByRole("button");
    entry.scrollIntoView = vi.fn();
    focus.focusSavedReceipt(done);
    vi.advanceTimersByTime(40);
    expect(entry.scrollIntoView).toHaveBeenCalledExactlyOnceWith({
      block: "end",
      inline: "nearest",
    });
  });

  it("keeps the user's later focus during the frame following readback", () => {
    const { focus } = harness();
    focus.focusSavedReceipt(done);
    const input = screen.getByRole("textbox");
    input.focus();
    vi.advanceTimersByTime(40);
    expect(input).toHaveFocus();
  });

  it("does not move focus to another target or another submission", () => {
    const { focus, switchTarget } = harness();
    focus.focusSavedReceipt(done);
    switchTarget();
    vi.advanceTimersByTime(40);
    expect(screen.getByRole("button")).not.toHaveFocus();
    focus.rememberSave(done.planId);
    focus.focusSavedReceipt(done);
    focus.rememberSave("another-plan");
    vi.advanceTimersByTime(40);
    expect(screen.getByRole("button")).not.toHaveFocus();
  });
});
