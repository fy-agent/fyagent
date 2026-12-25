import { projectLabel, threadDate, threadTitle } from "./session-labels";
import { useMemo, useState } from "react";
import { CaretDownIcon } from "@phosphor-icons/react/dist/csr/CaretDown";
import { CaretRightIcon } from "@phosphor-icons/react/dist/csr/CaretRight";
import { FolderSimpleIcon } from "@phosphor-icons/react/dist/csr/FolderSimple";
import { promptAppIconById } from "../../../shared/assets/apps";
import {
  getSessionStableKey,
  PROVIDER_LABELS,
  SUPPORTED_PROVIDER_IDS,
  type SessionMeta,
} from "../../../shared/features/session-migration";
import { formatTokenCount } from "../../../shared/features/usage-quota-ui/formatters";
import { Checkbox } from "../../../shared/ui/primitives";

export function SessionIcon({ id }: { id: string }) {
  const provider = SUPPORTED_PROVIDER_IDS.find((p) => p === id);
  return provider ? (
    <img
      className="fy-thread-icon"
      src={promptAppIconById[provider]}
      alt={PROVIDER_LABELS[provider]}
      width="18"
      height="18"
    />
  ) : (
    <span>{id}</span>
  );
}

function groupSessions(sessions: SessionMeta[]) {
  const map = new Map<string, SessionMeta[]>();
  const names = new Map<string, number>();
  for (const s of sessions) {
    const path =
      s.projectDir?.trim().replace(/[\\/]+$/, "") || s.projectDir?.trim() || "";
    const group = map.get(path);
    if (group) group.push(s);
    else {
      map.set(path, [s]);
      const name = projectLabel(path);
      names.set(name, 1 + (names.get(name) ?? 0));
    }
  }
  return Array.from(map, ([path, items]) => {
    const name = projectLabel(path);
    return {
      path,
      items,
      label: (names.get(name) ?? 0) > 1 ? path || name : name,
    };
  });
}

type Selection = {
  keys: ReadonlySet<string>;
  toggle: (items: SessionMeta[], checked: boolean) => void;
};
export function SessionRows({
  sessions,
  active,
  onSelect,
  selection,
  searching = false,
}: {
  sessions: SessionMeta[];
  active?: string | null;
  onSelect?: (key: string) => void;
  selection?: Selection;
  searching?: boolean;
}) {
  const groups = useMemo(() => groupSessions(sessions), [sessions]);
  const [changed, setChanged] = useState<Set<string>>(() => new Set());
  return (
    <>
      {groups.map(({ path, items, label }) => {
        const open =
          searching || (selection ? changed.has(path) : !changed.has(path));
        const count = selection
          ? items.filter((s) => selection.keys.has(getSessionStableKey(s)))
              .length
          : 0;
        return (
          <section className="fy-thread-project" key={path} aria-label={label}>
            <div className="fy-thread-project-head">
              {selection && (
                <Checkbox
                  label={`选择项目 ${label}`}
                  checked={
                    count === items.length
                      ? true
                      : count > 0
                        ? "indeterminate"
                        : false
                  }
                  onCheckedChange={() =>
                    selection.toggle(items, count !== items.length)
                  }
                />
              )}
              <button
                type="button"
                className="fy-thread-group"
                title={path || label}
                aria-expanded={open}
                onClick={() =>
                  setChanged((prev) => {
                    const next = new Set(prev);
                    if (next.has(path)) next.delete(path);
                    else next.add(path);
                    return next;
                  })
                }
              >
                {open ? (
                  <CaretDownIcon size={13} />
                ) : (
                  <CaretRightIcon size={13} />
                )}
                <FolderSimpleIcon size={17} />
                <strong>{label}</strong>
                <small>
                  {selection ? `${count} / ${items.length}` : items.length}
                </small>
              </button>
            </div>
            {open &&
              items.map((s) => {
                const key = getSessionStableKey(s);
                const title = threadTitle(s);
                const usage = s.totalTokens;
                const body = (
                  <>
                    <SessionIcon id={s.providerId} />
                    <span className="fy-thread-name">{title}</span>
                    <time>{threadDate(s)}</time>
                    {!selection && (
                      <span
                        className="fy-thread-count"
                        title={
                          usage == null
                            ? "软件未记录用量"
                            : `${usage.toLocaleString()} tokens`
                        }
                      >
                        {usage == null
                          ? "—"
                          : `${formatTokenCount(usage)} tokens`}
                      </span>
                    )}
                  </>
                );
                return selection ? (
                  <div className="fy-thread-check" key={key}>
                    <Checkbox
                      checked={selection.keys.has(key)}
                      label={`选择会话 ${title}`}
                      onCheckedChange={() =>
                        selection.toggle([s], !selection.keys.has(key))
                      }
                    />
                    <button
                      className="fy-thread-row"
                      type="button"
                      title={title}
                      onClick={() =>
                        selection.toggle([s], !selection.keys.has(key))
                      }
                    >
                      {body}
                    </button>
                  </div>
                ) : (
                  <button
                    key={key}
                    type="button"
                    className="fy-thread-row"
                    title={title}
                    aria-current={key === active ? "true" : undefined}
                    onClick={() => onSelect?.(key)}
                  >
                    {body}
                  </button>
                );
              })}
          </section>
        );
      })}
    </>
  );
}
