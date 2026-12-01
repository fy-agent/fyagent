import { getSkillTargetIcon } from "../assets/apps";
import type { SkillTargetId } from "../features/types";
import { Switch } from "./primitives";
import { Button, PressableButton } from "./Button";
import type { DialogOriginRef } from "./dialogOrigin";

type TargetOption<T extends SkillTargetId> = { id: T; label: string };

type SwitchAssignmentPanelProps<T extends SkillTargetId> = {
  dialogOriginRef?: DialogOriginRef;
  mode?: "switch";
  apps: Record<string, boolean | undefined>;
  disabled?: boolean;
  disabledTargets?: readonly T[];
  labelSuffix: string;
  onToggle: (app: T, enabled: boolean) => void;
  targets: ReadonlyArray<TargetOption<T>>;
};

type RadioAssignmentPanelProps<T extends SkillTargetId> = {
  mode: "radio";
  value: T;
  onChange: (value: T) => void;
  disabled?: boolean;
  ariaLabel: string;
  targets: ReadonlyArray<TargetOption<T>>;
};

type CheckboxAssignmentPanelProps<T extends SkillTargetId> = {
  mode: "checkbox";
  values: readonly T[];
  onChange: (values: T[]) => void;
  disabled?: boolean;
  ariaLabel: string;
  targets: ReadonlyArray<TargetOption<T>>;
};

export type AssignmentPanelProps<T extends SkillTargetId> =
  | SwitchAssignmentPanelProps<T>
  | RadioAssignmentPanelProps<T>
  | CheckboxAssignmentPanelProps<T>;

function TargetIcon({ id }: { id: SkillTargetId }) {
  return (
    <img
      className="fy-feature-assignment-icon"
      src={getSkillTargetIcon(id)}
      alt=""
      aria-hidden="true"
    />
  );
}

export function AssignmentPanel<T extends SkillTargetId>(
  props: AssignmentPanelProps<T>,
) {
  if (props.mode === "radio") {
    return (
      <div
        className="fy-feature-target-picker"
        role="radiogroup"
        aria-label={props.ariaLabel}
      >
        {props.targets.map((app) => {
          const selected = app.id === props.value;
          return (
            <PressableButton
              key={app.id}
              type="button"
              role="radio"
              aria-checked={selected}
              className="fy-feature-target-option"
              disabled={props.disabled}
              onClick={() => props.onChange(app.id)}
            >
              <TargetIcon id={app.id} />
              <span>{app.label}</span>
            </PressableButton>
          );
        })}
      </div>
    );
  }

  if (props.mode === "checkbox") {
    const selectedSet = new Set<T>(props.values);
    const allSelected =
      props.targets.length > 0 &&
      props.targets.every((target) => selectedSet.has(target.id));

    const toggleTarget = (id: T) => {
      const next = new Set(selectedSet);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      props.onChange(
        props.targets
          .filter((target) => next.has(target.id))
          .map((target) => target.id),
      );
    };

    return (
      <div className="fy-feature-target-picker-wrap">
        <div className="fy-feature-target-picker-header">
          <span className="fy-feature-target-picker-count">
            已选 {selectedSet.size} / {props.targets.length} 个软件
          </span>
          <Button
            type="button"
            disabled={props.disabled}
            onClick={() =>
              props.onChange(
                allSelected ? [] : props.targets.map((target) => target.id),
              )
            }
          >
            {allSelected ? "全部取消" : "全选"}
          </Button>
        </div>
        <div
          className="fy-feature-target-picker fy-feature-target-picker-multi"
          role="group"
          aria-label={props.ariaLabel}
        >
          {props.targets.map((app) => {
            const selected = selectedSet.has(app.id);
            return (
              <PressableButton
                key={app.id}
                type="button"
                role="checkbox"
                aria-checked={selected}
                className="fy-feature-target-option"
                disabled={props.disabled}
                onClick={() => toggleTarget(app.id)}
              >
                <span
                  className="fy-feature-target-check"
                  aria-hidden="true"
                  data-checked={selected ? "true" : undefined}
                >
                  {selected ? "✓" : ""}
                </span>
                <TargetIcon id={app.id} />
                <span>{app.label}</span>
              </PressableButton>
            );
          })}
        </div>
      </div>
    );
  }

  return (
    <div className="fy-feature-assignments">
      <h3>应用分配</h3>
      {props.targets.map((app) => (
        <label key={app.id} className="fy-feature-assignment">
          <span className="fy-feature-assignment-label">
            <TargetIcon id={app.id} />
            <span>{app.label}</span>
          </span>
          <Switch
            dialogOriginRef={props.dialogOriginRef}
            checked={Boolean(props.apps[app.id])}
            onCheckedChange={(checked) => props.onToggle(app.id, checked)}
            label={`${app.label} ${props.labelSuffix}`}
            disabled={props.disabled || props.disabledTargets?.includes(app.id)}
          />
        </label>
      ))}
    </div>
  );
}
