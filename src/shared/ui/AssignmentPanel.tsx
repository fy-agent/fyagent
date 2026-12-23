import { getSkillTargetIcon } from "../assets/apps";
import type { SkillTargetId } from "../features/types";
import { Checkbox, Switch } from "./primitives";
import { PressableButton } from "./Button";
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
  values: ReadonlyArray<T>;
  onChange: (values: T[]) => void;
  disabled?: boolean;
  ariaLabel: string;
  targets: ReadonlyArray<TargetOption<T>>;
  detectedIds?: ReadonlySet<T>;
};

export type AssignmentPanelProps<T extends SkillTargetId> =
  | SwitchAssignmentPanelProps<T>
  | RadioAssignmentPanelProps<T>
  | CheckboxAssignmentPanelProps<T>;

const DARK_MONOCHROME_TARGET_IDS: ReadonlySet<SkillTargetId> = new Set([
  "codex",
  "grokbuild",
  "opencode",
]);

function TargetIcon({ id }: { id: SkillTargetId }) {
  return (
    <img
      className="fy-feature-assignment-icon"
      data-monochrome={DARK_MONOCHROME_TARGET_IDS.has(id) ? "true" : undefined}
      src={getSkillTargetIcon(id)}
      alt=""
      aria-hidden="true"
    />
  );
}

export function AssignmentPanel<T extends SkillTargetId>(
  props: AssignmentPanelProps<T>,
) {
  const uniqueTargets: TargetOption<T>[] = [];
  const seen = new Set<T>();
  for (const target of props.targets) {
    if (seen.has(target.id)) continue;
    seen.add(target.id);
    uniqueTargets.push(target);
  }

  if (props.mode === "radio") {
    return (
      <div
        className="fy-feature-target-picker"
        role="radiogroup"
        aria-label={props.ariaLabel}
      >
        {uniqueTargets.map((app) => {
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
    return (
      <div
        className="fy-feature-target-picker fy-feature-target-picker-multi"
        role="group"
        aria-label={props.ariaLabel}
      >
        {uniqueTargets.map((app) => {
          const selected = props.values.includes(app.id);
          const detected = props.detectedIds?.has(app.id);
          return (
            <label
              key={app.id}
              className="fy-feature-target-option"
              data-selected={selected ? "true" : undefined}
            >
              <Checkbox
                checked={selected}
                disabled={props.disabled}
                label={app.label}
                onCheckedChange={(checked) => {
                  const next = uniqueTargets
                    .map((item) => item.id)
                    .filter((id) =>
                      checked
                        ? id === app.id || props.values.includes(id)
                        : id !== app.id && props.values.includes(id),
                    );
                  props.onChange(next);
                }}
              />
              <TargetIcon id={app.id} />
              <span className="fy-feature-target-option-label">
                {app.label}
              </span>
              {detected ? (
                <span className="fy-feature-target-detected">已安装</span>
              ) : null}
            </label>
          );
        })}
      </div>
    );
  }

  return (
    <div className="fy-feature-assignments">
      <h3>应用分配</h3>
      {uniqueTargets.map((app) => (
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
