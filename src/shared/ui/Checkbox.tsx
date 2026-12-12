import {
  forwardRef,
  useCallback,
  useLayoutEffect,
  useRef,
  useState,
  type ChangeEvent,
  type InputHTMLAttributes,
} from "react";
import { classNames } from "../design-system/classNames";

export type CheckboxCheckedState = boolean | "indeterminate";

export interface CheckboxProps
  extends Omit<InputHTMLAttributes<HTMLInputElement>, "type" | "checked"> {
  /** Controlled checked state. Pass "indeterminate" for mixed selection. */
  checked?: CheckboxCheckedState;
  /** Explicit mixed/indeterminate flag (also supported via checked="indeterminate"). */
  indeterminate?: boolean;
  /** Accessible name fallback when aria-label/aria-labelledby is not supplied. */
  label?: string;
  /** Boolean convenience handler compatible with existing FyAgent consumers. */
  onCheckedChange?: (checked: boolean) => void;
}

export const Checkbox = forwardRef<HTMLInputElement, CheckboxProps>(
  (
    {
      checked,
      indeterminate,
      label,
      disabled,
      className,
      onChange,
      onCheckedChange,
      "aria-label": ariaLabel,
      "aria-checked": ariaChecked,
      ...rest
    },
    forwardedRef,
  ) => {
    const innerRef = useRef<HTMLInputElement | null>(null);
    const isControlled = checked !== undefined;
    const propIndeterminate =
      checked === "indeterminate" || Boolean(indeterminate);
    const [uncontrolledMixedCleared, setUncontrolledMixedCleared] =
      useState(false);
    const [prevPropIndeterminate, setPrevPropIndeterminate] =
      useState(propIndeterminate);
    if (prevPropIndeterminate !== propIndeterminate) {
      setPrevPropIndeterminate(propIndeterminate);
      setUncontrolledMixedCleared(false);
    }
    const isIndeterminate = isControlled
      ? propIndeterminate
      : propIndeterminate && !uncontrolledMixedCleared;
    const nativeChecked = isIndeterminate ? false : checked;

    const assignRef = useCallback(
      (node: HTMLInputElement | null) => {
        innerRef.current = node;
        if (typeof forwardedRef === "function") {
          forwardedRef(node);
        } else if (forwardedRef) {
          forwardedRef.current = node;
        }
      },
      [forwardedRef],
    );

    useLayoutEffect(() => {
      if (innerRef.current) {
        innerRef.current.indeterminate = isIndeterminate;
      }
    }, [isIndeterminate, isControlled, nativeChecked]);

    const handleChange = (event: ChangeEvent<HTMLInputElement>) => {
      if (disabled) return;
      const nextChecked = event.currentTarget.checked;
      if (!isControlled && isIndeterminate) {
        setUncontrolledMixedCleared(true);
      }
      onChange?.(event);
      onCheckedChange?.(nextChecked);
      if (isControlled && isIndeterminate && innerRef.current) {
        innerRef.current.indeterminate = true;
      }
    };

    const dataState = isIndeterminate
      ? "indeterminate"
      : isControlled
        ? nativeChecked
          ? "checked"
          : "unchecked"
        : undefined;

    const resolvedAriaChecked = isIndeterminate
      ? "mixed"
      : ariaChecked !== undefined
        ? ariaChecked
        : isControlled
          ? nativeChecked
            ? "true"
            : "false"
          : undefined;

    return (
      <input
        {...rest}
        ref={assignRef}
        type="checkbox"
        className={classNames("fy-control-checkbox", className)}
        {...(isControlled ? { checked: Boolean(nativeChecked) } : {})}
        disabled={disabled}
        aria-label={ariaLabel ?? label}
        aria-checked={resolvedAriaChecked}
        data-state={dataState}
        onChange={handleChange}
      />
    );
  },
);

Checkbox.displayName = "Checkbox";
