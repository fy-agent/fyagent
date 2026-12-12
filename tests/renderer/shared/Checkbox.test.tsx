import { createRef, useState } from "react";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { Checkbox, type CheckboxCheckedState } from "@/shared/ui/Checkbox";
import { Checkbox as PrimitiveCheckbox } from "@/shared/ui/primitives";

describe("Checkbox", () => {
  it("renders a native checkbox input and is re-exported by primitives", () => {
    expect(PrimitiveCheckbox).toBe(Checkbox);

    const ref = createRef<HTMLInputElement>();
    render(
      <Checkbox
        ref={ref}
        checked={false}
        onCheckedChange={vi.fn()}
        label="启用同步"
        name="sync-enabled"
        value="yes"
      />,
    );

    const checkbox = screen.getByRole("checkbox", {
      name: "启用同步",
    }) as HTMLInputElement;
    expect(checkbox.tagName).toBe("INPUT");
    expect(checkbox.type).toBe("checkbox");
    expect(checkbox.name).toBe("sync-enabled");
    expect(checkbox.value).toBe("yes");
    expect(ref.current).toBe(checkbox);
    expect(checkbox).not.toBeChecked();
    expect(checkbox.indeterminate).toBe(false);
    expect(checkbox).toHaveAttribute("data-state", "unchecked");
    expect(checkbox).toHaveAttribute("aria-checked", "false");
  });

  it("supports controlled checked transitions and triggers both onChange and onCheckedChange", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const onCheckedChange = vi.fn();

    function ControlledFixture() {
      const [checked, setChecked] = useState(false);
      return (
        <Checkbox
          checked={checked}
          label="自动应用"
          onChange={(event) => onChange(event.currentTarget.checked)}
          onCheckedChange={(next) => {
            onCheckedChange(next);
            setChecked(next);
          }}
        />
      );
    }

    render(<ControlledFixture />);
    const checkbox = screen.getByRole("checkbox", {
      name: "自动应用",
    }) as HTMLInputElement;
    expect(checkbox).not.toBeChecked();

    await user.click(checkbox);
    expect(checkbox).toBeChecked();
    expect(checkbox).toHaveAttribute("data-state", "checked");
    expect(onChange).toHaveBeenNthCalledWith(1, true);
    expect(onCheckedChange).toHaveBeenNthCalledWith(1, true);

    await user.click(checkbox);
    expect(checkbox).not.toBeChecked();
    expect(checkbox).toHaveAttribute("data-state", "unchecked");
    expect(onChange).toHaveBeenNthCalledWith(2, false);
    expect(onCheckedChange).toHaveBeenNthCalledWith(2, false);
  });

  it("supports uncontrolled defaultChecked and native label toggling", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const onCheckedChange = vi.fn();

    render(
      <label>
        <Checkbox
          defaultChecked
          onChange={(event) => onChange(event.currentTarget.checked)}
          onCheckedChange={onCheckedChange}
        />
        <span>保留原配置</span>
      </label>,
    );

    const checkbox = screen.getByRole("checkbox", { name: "保留原配置" });
    expect(checkbox).toBeChecked();

    await user.click(screen.getByText("保留原配置"));
    expect(checkbox).not.toBeChecked();
    expect(onChange).toHaveBeenCalledWith(false);
    expect(onCheckedChange).toHaveBeenCalledWith(false);
  });

  it("supports mixed/indeterminate state via both checked='indeterminate' and indeterminate prop", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const onCheckedChange = vi.fn();

    function TriStateFixture() {
      const [state, setState] = useState<CheckboxCheckedState>("indeterminate");
      return (
        <Checkbox
          checked={state}
          label="全选目标"
          onChange={(event) => onChange(event.currentTarget.checked)}
          onCheckedChange={(next) => {
            onCheckedChange(next);
            setState(next);
          }}
        />
      );
    }

    const { rerender } = render(<TriStateFixture />);
    const checkbox = screen.getByRole("checkbox", {
      name: "全选目标",
    }) as HTMLInputElement;

    expect(checkbox.indeterminate).toBe(true);
    expect(checkbox.checked).toBe(false);
    expect(checkbox).toBePartiallyChecked();
    expect(checkbox).toHaveAttribute("aria-checked", "mixed");
    expect(checkbox).toHaveAttribute("data-state", "indeterminate");

    await user.click(checkbox);
    expect(checkbox.indeterminate).toBe(false);
    expect(checkbox).toBeChecked();
    expect(checkbox).toHaveAttribute("aria-checked", "true");
    expect(checkbox).toHaveAttribute("data-state", "checked");
    expect(onChange).toHaveBeenCalledWith(true);
    expect(onCheckedChange).toHaveBeenCalledWith(true);

    rerender(
      <Checkbox
        checked={false}
        indeterminate
        label="独立混合态"
        onCheckedChange={vi.fn()}
      />,
    );
    const mixedInput = screen.getByRole("checkbox", {
      name: "独立混合态",
    }) as HTMLInputElement;
    expect(mixedInput.indeterminate).toBe(true);
    expect(mixedInput).toHaveAttribute("aria-checked", "mixed");
    expect(mixedInput).toHaveAttribute("data-state", "indeterminate");

    // Clicking a controlled indeterminate checkbox whose parent keeps it mixed
    // must still re-sync the DOM indeterminate property after render.
    const controlledSpy = vi.fn();
    rerender(
      <Checkbox
        checked="indeterminate"
        label="受控混合态"
        onCheckedChange={controlledSpy}
      />,
    );
    const controlledMixed = screen.getByRole("checkbox", {
      name: "受控混合态",
    }) as HTMLInputElement;
    await user.click(controlledMixed);
    expect(controlledSpy).toHaveBeenCalledWith(true);
    expect(controlledMixed.indeterminate).toBe(true);
    expect(controlledMixed).toHaveAttribute("aria-checked", "mixed");
  });

  it("clears mixed aria-checked and data-state when an uncontrolled indeterminate checkbox is toggled", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const onCheckedChange = vi.fn();

    render(
      <Checkbox
        indeterminate
        label="非受控混合态"
        onChange={(event) => onChange(event.currentTarget.checked)}
        onCheckedChange={onCheckedChange}
      />,
    );

    const checkbox = screen.getByRole("checkbox", {
      name: "非受控混合态",
    }) as HTMLInputElement;
    expect(checkbox.indeterminate).toBe(true);
    expect(checkbox).toHaveAttribute("aria-checked", "mixed");
    expect(checkbox).toHaveAttribute("data-state", "indeterminate");

    await user.click(checkbox);
    expect(checkbox.indeterminate).toBe(false);
    expect(checkbox).toBeChecked();
    expect(checkbox).not.toHaveAttribute("aria-checked", "mixed");
    expect(checkbox).not.toHaveAttribute("data-state", "indeterminate");
    expect(onChange).toHaveBeenNthCalledWith(1, true);
    expect(onCheckedChange).toHaveBeenNthCalledWith(1, true);

    await user.keyboard(" ");
    expect(checkbox.indeterminate).toBe(false);
    expect(checkbox).not.toBeChecked();
    expect(checkbox).not.toHaveAttribute("aria-checked", "mixed");
    expect(checkbox).not.toHaveAttribute("data-state", "indeterminate");
    expect(onChange).toHaveBeenNthCalledWith(2, false);
    expect(onCheckedChange).toHaveBeenNthCalledWith(2, false);
  });

  it("supports keyboard focus and Space key toggling without activating on Enter", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const onCheckedChange = vi.fn();

    function KeyboardFixture() {
      const [checked, setChecked] = useState(false);
      return (
        <Checkbox
          checked={checked}
          label="键盘切换选项"
          onChange={(event) => onChange(event.currentTarget.checked)}
          onCheckedChange={(next) => {
            onCheckedChange(next);
            setChecked(next);
          }}
        />
      );
    }

    render(<KeyboardFixture />);
    const checkbox = screen.getByRole("checkbox", { name: "键盘切换选项" });

    await user.tab();
    expect(checkbox).toHaveFocus();

    await user.keyboard("{Enter}");
    expect(checkbox).not.toBeChecked();
    expect(onChange).not.toHaveBeenCalled();

    await user.keyboard(" ");
    expect(checkbox).toBeChecked();
    expect(onChange).toHaveBeenNthCalledWith(1, true);
    expect(onCheckedChange).toHaveBeenNthCalledWith(1, true);

    await user.keyboard(" ");
    expect(checkbox).not.toBeChecked();
    expect(onChange).toHaveBeenNthCalledWith(2, false);
    expect(onCheckedChange).toHaveBeenNthCalledWith(2, false);
  });

  it("blocks pointer and keyboard changes when disabled", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const onCheckedChange = vi.fn();

    render(
      <Checkbox
        checked={false}
        disabled
        label="禁用选项"
        onChange={onChange}
        onCheckedChange={onCheckedChange}
      />,
    );

    const checkbox = screen.getByRole("checkbox", { name: "禁用选项" });
    expect(checkbox).toBeDisabled();

    await user.click(checkbox);
    await user.tab();
    expect(checkbox).not.toHaveFocus();
    await user.keyboard(" ");

    expect(checkbox).not.toBeChecked();
    expect(onChange).not.toHaveBeenCalled();
    expect(onCheckedChange).not.toHaveBeenCalled();
  });
});
