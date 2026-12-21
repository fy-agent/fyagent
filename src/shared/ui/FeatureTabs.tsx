import { useRef, useState, type HTMLAttributes, type ReactNode } from "react";
import { usePressFeedback } from "./usePressFeedback";
import type { DialogOriginRef } from "./dialogOrigin";

import { classNames } from "../design-system/classNames";
import { SelectionLens, SelectionLensTrack } from "./SelectionLens";
import { TabsPrimitive as Tabs } from "./vendor";

export type FeatureTabOption<T extends string> = {
  id: T;
  label: ReactNode;
  disabled?: boolean;
};

function safeIdPart(value: string): string {
  return value.replace(/[^a-zA-Z0-9_-]/gu, "-");
}

export function featureTabTriggerId(tabsId: string, value: string): string {
  return `${tabsId}-trigger-${safeIdPart(value)}`;
}

export function featureTabPanelId(tabsId: string, value: string): string {
  return `${tabsId}-panel-${safeIdPart(value)}`;
}

export function FeatureTabs<T extends string>({
  originRef,
  id,
  label,
  value,
  onChange,
  options,
  activationMode = "automatic",
  disabled = false,
  className,
}: {
  originRef?: DialogOriginRef;
  id: string;
  label: string;
  value: T;
  onChange: (value: T) => void;
  options: ReadonlyArray<FeatureTabOption<T>>;
  activationMode?: "automatic" | "manual";
  disabled?: boolean;
  className?: string;
}) {
  // WebKit skips the display: contents list. Enter on the selected button,
  // letting Radix move the tab stop before selection only in manual mode.
  const [manualFocus, setManualFocus] = useState(false);
  return (
    <Tabs.Root
      className={classNames("fy-feature-tabs", className)}
      value={value}
      activationMode={activationMode}
      orientation="horizontal"
      onValueChange={(nextValue) => {
        if (disabled) return;
        const option = options.find((candidate) => candidate.id === nextValue);
        if (option && !option.disabled) {
          if (originRef)
            originRef.current = document.getElementById(
              featureTabTriggerId(id, option.id),
            );
          onChange(option.id);
        }
      }}
    >
      <SelectionLensTrack id={id} className="fy-feature-tabs-list">
        <Tabs.List
          className="fy-feature-tabs-list-semantic"
          aria-label={label}
          tabIndex={-1}
          onFocus={() => {
            if (activationMode === "manual") setManualFocus(true);
          }}
          onBlur={() => {
            if (manualFocus) setManualFocus(false);
          }}
        >
          {options.map((option) => {
            const selected = option.id === value;
            return (
              <FeatureTabTrigger
                key={option.id}
                id={featureTabTriggerId(id, option.id)}
                value={option.id}
                className="fy-feature-tab"
                aria-controls={featureTabPanelId(id, option.id)}
                selected={selected}
                disabled={disabled || Boolean(option.disabled)}
                {...(manualFocus ? {} : { tabIndex: selected ? 0 : -1 })}
              >
                {option.label}
              </FeatureTabTrigger>
            );
          })}
        </Tabs.List>
      </SelectionLensTrack>
    </Tabs.Root>
  );
}

function FeatureTabTrigger({
  selected,
  disabled = false,
  children,
  ...props
}: {
  selected: boolean;
  disabled?: boolean;
  tabIndex?: number;
  children: ReactNode;
  id: string;
  value: string;
  className: string;
  "aria-controls": string;
}) {
  const ref = useRef<HTMLButtonElement>(null);
  const labelRef = useRef<HTMLSpanElement>(null);
  usePressFeedback(ref, disabled, labelRef);
  return (
    <Tabs.Trigger {...props} disabled={disabled} ref={ref}>
      <SelectionLens active={selected} />
      <span ref={labelRef} className="fy-feature-tab-label">
        {children}
      </span>
    </Tabs.Trigger>
  );
}

export function FeatureTabPanel<T extends string>({
  tabsId,
  value,
  active,
  unmountOnExit = false,
  layout,
  className,
  children,
  ...props
}: Omit<HTMLAttributes<HTMLDivElement>, "id" | "role"> & {
  tabsId: string;
  value: T;
  active: boolean;
  unmountOnExit?: boolean;
  /** A page workspace fills the remaining height; ordinary form tabs stay in flow. */
  layout: "flow" | "workspace";
  children: ReactNode;
}) {
  if (!active && unmountOnExit) {
    return null;
  }
  return (
    <div
      id={featureTabPanelId(tabsId, value)}
      role="tabpanel"
      aria-labelledby={featureTabTriggerId(tabsId, value)}
      className={classNames("fy-feature-tab-panel", className)}
      data-layout={layout}
      hidden={!active}
      tabIndex={0}
      {...props}
    >
      {children}
    </div>
  );
}
