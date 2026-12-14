import { CaretDownIcon } from "@phosphor-icons/react/dist/csr/CaretDown";
import { XIcon } from "@phosphor-icons/react/dist/csr/X";
import { useMemo, useState, type ReactNode } from "react";

import { resolveModelVendorIcon } from "../../shared/assets/models";
import { classNames } from "../../shared/design-system/classNames";
import { FeatureSearch } from "../../shared/ui/FeatureSearch";
import { Button, PressableButton } from "../../shared/ui/Button";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "../../shared/ui/Collapsible";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import {
  DEFAULT_VISIBLE_MODEL_CHIP_LIMIT,
  modelGroupDisplayLabel,
  partitionModelChips,
} from "./modelChipPartition";
import { groupModelIds } from "./workBuddyModels";

export function ModelVendorIcon({
  modelId,
  ownedBy,
}: {
  modelId: string;
  ownedBy?: string | null;
}) {
  return (
    <img
      className="fy-models-chip-icon"
      src={resolveModelVendorIcon(modelId, ownedBy)}
      alt=""
      aria-hidden
    />
  );
}

export function GroupedModelChips({
  removeOriginRef,
  ids,
  removable = false,
  removeDisabled = false,
  onRemove,
  selectedId,
  selectedIds,
  selectDisabled = false,
  onSelect,
  ownedByById,
  renderTrailing,
  initialVisibleLimit = DEFAULT_VISIBLE_MODEL_CHIP_LIMIT,
  disableCollapse = false,
  emptyLabel,
}: {
  ids: readonly string[];
  removable?: boolean;
  removeDisabled?: boolean;
  onRemove?: (modelId: string) => void;
  removeOriginRef?: DialogOriginRef;
  selectedId?: string;
  selectedIds?: readonly string[];
  selectDisabled?: boolean;
  onSelect?: (modelId: string) => void;
  ownedByById?: Readonly<Record<string, string>>;
  renderTrailing?: (modelId: string) => ReactNode;
  initialVisibleLimit?: number;
  disableCollapse?: boolean;
  emptyLabel: string;
}) {
  const [expanded, setExpanded] = useState(false);
  const partition = useMemo(
    () =>
      partitionModelChips(ids, {
        limit: disableCollapse ? Number.POSITIVE_INFINITY : initialVisibleLimit,
        selectedId,
        selectedIds,
        expanded,
      }),
    [
      disableCollapse,
      expanded,
      ids,
      initialVisibleLimit,
      selectedId,
      selectedIds,
    ],
  );
  const groups = useMemo(
    () => groupModelIds(partition.visibleIds),
    [partition.visibleIds],
  );
  const [collapsed, setCollapsed] = useState<Set<string>>(() => new Set());

  if (ids.length === 0) {
    return <p className="fy-models-muted">{emptyLabel}</p>;
  }

  return (
    <div className="fy-models-groups">
      {groups.map((group) => {
        const isCollapsed = collapsed.has(group.type);
        const displayLabel = modelGroupDisplayLabel(group.type);
        return (
          <Collapsible
            key={group.type}
            asChild
            open={!isCollapsed}
            onOpenChange={(open) => {
              setCollapsed((current) => {
                const next = new Set(current);
                if (open) next.delete(group.type);
                else next.add(group.type);
                return next;
              });
            }}
          >
            <section className="fy-models-group">
              <CollapsibleTrigger asChild>
                <PressableButton
                  type="button"
                  className="fy-models-group-toggle"
                  aria-expanded={!isCollapsed}
                  aria-label={`${displayLabel} 分组`}
                >
                  <span>{displayLabel}</span>
                  <span className="fy-models-group-count">
                    {group.ids.length}
                  </span>
                  <CaretDownIcon
                    className={classNames(
                      "fy-models-caret",
                      isCollapsed && "fy-models-caret-collapsed",
                    )}
                    size={14}
                    aria-hidden
                  />
                </PressableButton>
              </CollapsibleTrigger>
              <CollapsibleContent open={!isCollapsed}>
                <ul className="fy-models-chips">
                  {group.ids.map((modelId) => {
                    const selected =
                      selectedIds?.includes(modelId) ?? selectedId === modelId;
                    const content = (
                      <>
                        <ModelVendorIcon
                          modelId={modelId}
                          ownedBy={ownedByById?.[modelId]}
                        />
                        <code>{modelId}</code>
                      </>
                    );
                    return (
                      <li
                        key={modelId}
                        className={classNames(
                          "fy-models-chip",
                          selected && "fy-models-chip-selected",
                        )}
                      >
                        {onSelect ? (
                          <PressableButton
                            type="button"
                            className="fy-models-chip-select"
                            aria-pressed={selected}
                            disabled={selectDisabled}
                            onClick={() => onSelect(modelId)}
                          >
                            {content}
                          </PressableButton>
                        ) : (
                          content
                        )}
                        {renderTrailing?.(modelId)}
                        {removable ? (
                          <PressableButton
                            dialogOriginRef={removeOriginRef}
                            type="button"
                            className="fy-models-chip-remove"
                            aria-label={`移除模型 ${modelId}`}
                            disabled={removeDisabled}
                            onClick={() => onRemove?.(modelId)}
                          >
                            <XIcon size={12} aria-hidden />
                          </PressableButton>
                        ) : null}
                      </li>
                    );
                  })}
                </ul>
              </CollapsibleContent>
            </section>
          </Collapsible>
        );
      })}
      {partition.isCollapsible ? (
        <div className="fy-models-chips-toggle">
          <Button
            aria-expanded={expanded}
            data-hidden-count={partition.hiddenCount}
            onClick={() => setExpanded((current) => !current)}
          >
            {expanded ? "收起部分模型" : `展开全部 (${partition.totalCount})`}
          </Button>
        </div>
      ) : null}
    </div>
  );
}

export function ModelSearchField({
  id,
  label,
  value,
  onChange,
}: {
  id: string;
  label: string;
  value: string;
  onChange: (value: string) => void;
}) {
  return (
    <label className="fy-control-field fy-models-search" htmlFor={id}>
      {label}
      <FeatureSearch
        id={id}
        ariaLabel={label}
        value={value}
        onValueChange={onChange}
        placeholder="按模型 ID 筛选"
      />
    </label>
  );
}
